using System.Buffers.Binary;

using Horizon.Content;
using Horizon.Graphics.Vulkan;

using Silk.NET.Vulkan;

namespace Horizon.Graphics;

/// <summary>
/// A compiled program, its stages as the GPU has them and the layout of its <c>Params</c> block. Loading one is a
/// line, and it is only compiled the first time anybody asks for it (and kept on disk after, see <see cref="ShaderCompiler"/>).
/// <code>
/// Shader shader = Shader.Load("shaders/spritebatch", "sprites");
/// </code>
/// Most things don't hold one of these, they hold a <see cref="Technique"/>, which is the shader and its uniforms.
/// </summary>
public sealed class Shader : GpuResource
{
    /// <summary>One stage of the program, with the module it is in and the entry point to start at.</summary>
    internal readonly record struct Stage(ShaderStage Kind, Silk.NET.Vulkan.ShaderModule Module, string EntryPoint);

    private readonly GraphicsDevice? device;

    internal readonly List<Stage> Modules = [];
    internal Pipeline ComputePipeline;

    /// <summary>Whether this is a compute program, which is dispatched rather than drawn with.</summary>
    public bool IsCompute { get; private set; }

    /// <summary>
    /// Whether any stage of this program declares a separate sampler binding (set 1, bindings 12..19) as legacy HLSL
    /// shaders do. Slang shaders use combined image samplers (bindings 0..7) and skip pushing those bindings.
    /// </summary>
    internal bool UsesSeparateSamplers { get; private set; }

    /// <summary>Where every member of the Params block sits, for <see cref="Technique"/>.</summary>
    public UniformBlockLayout Params { get; internal set; } = UniformBlockLayout.Empty;

    /// <summary>How big a work group of a compute program is, as the shader declares it. Zeros for a program that isn't compute.</summary>
    public uint[] WorkGroupSize { get; private set; } = [0, 0, 0];

    /// <summary>Incremented each time this shader is successfully reloaded in-place, invalidating cached pipelines and Technique parameter layouts.</summary>
    public int Generation { get; private set; }

    /// <summary>The description this shader was compiled from (empty for <see cref="Invalid"/> or inline test shaders).</summary>
    public ShaderDescription Description { get; private set; }

    /// <summary>Resolved source and <c>#include</c> file paths this shader depends on.</summary>
    public IReadOnlyList<string> SourceDependencies { get; private set; } = [];

    public override bool IsValid => base.IsValid && (Modules.Count > 0 || (device is null && Params.Size > 0));

    public static Shader Invalid { get; } = new();

    private Shader() : base(invalid: true)
    { }

    // Parameterless/layout-only constructor for unit testing Technique uniform migration without a GPU.
    internal Shader(UniformBlockLayout paramsLayout, string name)
    {
        Name = name;
        Params = paramsLayout;
    }

    internal void BumpTestGeneration(UniformBlockLayout nextParams)
    {
        Params = nextParams;
        Generation++;
    }

    internal Shader(GraphicsDevice device, CompiledShader compiled, in ShaderDescription description, string name)
    {
        this.device = device;
        Name = name;
        Description = description;
        Params = compiled.Params;
        SourceDependencies = [.. compiled.Dependencies];

        var (stages, isCompute, workGroupSize, usesSeparateSamplers) = BuildStages(device, compiled);
        Modules.AddRange(stages);
        IsCompute = isCompute;
        WorkGroupSize = workGroupSize;
        UsesSeparateSamplers = usesSeparateSamplers;
        device.LabelShader(this);
    }

    private static unsafe (List<Stage> Stages, bool IsCompute, uint[] WorkGroupSize, bool UsesSeparateSamplers) BuildStages(GraphicsDevice device, CompiledShader compiled)
    {
        var stages = new List<Stage>(compiled.Stages.Count);
        var modules = new Dictionary<ReadOnlyMemory<byte>, Silk.NET.Vulkan.ShaderModule>();
        bool isCompute = false;
        uint[] workGroupSize = [0, 0, 0];
        bool usesSeparateSamplers = false;

        try
        {
            foreach (var stage in compiled.Stages)
            {
                ReadOnlyMemory<byte> spirv = stage.SpirvMemory;
                if (!modules.TryGetValue(spirv, out Silk.NET.Vulkan.ShaderModule module))
                {
                    modules[spirv] = module = device.CreateShaderModule(spirv.Span);
                    if (!usesSeparateSamplers && UsesSeparateSamplersInSpirv(spirv.Span))
                        usesSeparateSamplers = true;
                }

                stages.Add(new Stage(stage.Stage, module, stage.EntryPoint));

                if (stage.Stage == ShaderStage.Compute)
                {
                    isCompute = true;
                    if (stage.ThreadGroupSize.Length == 3)
                        workGroupSize = stage.ThreadGroupSize;
                }
            }
        }
        catch
        {
            foreach (var module in modules.Values)
                device.Vk.DestroyShaderModule(device.Device, module, null);
            throw;
        }

        return (stages, isCompute, workGroupSize, usesSeparateSamplers);
    }

    /// <summary>
    /// Loads and compiles a program out of every file of a name in a folder, so "shaders/post" and "blur" is blur.slang
    /// in there. Only compiled the first time, everybody who asks after gets the same one.
    /// </summary>
    /// <returns>The shader, or <see cref="Invalid"/> if it didn't compile (and what the compiler had to say about that is in the log).</returns>
    public static Shader Load(string directory, string name) =>
        Load($"{directory}/{name}", ShaderDescription.FromPath(directory, name));

    /// <summary>Compiles a program out of whatever a description says, and keeps it under a name for everybody who asks after.</summary>
    public static Shader Load(string name, in ShaderDescription description) =>
        ObjectManager.Instance.Shaders.CreateOrGet(name, description) ?? Invalid;

    /// <summary>How many work groups a dispatch over so many items needs, one way, for a compute program.</summary>
    public uint GroupsFor(uint items, int axis = 0)
    {
        uint size = axis < WorkGroupSize.Length ? WorkGroupSize[axis] : 0;
        return size == 0 ? items : (items + size - 1) / size;
    }

    /// <summary>
    /// Returns true when this shader depends on <paramref name="path"/> (either directly or via a <c>#include</c>).
    /// </summary>
    public bool DependsOn(string path)
    {
        if (string.IsNullOrWhiteSpace(path))
            return false;

        string resolved = ContentFiles.ResolvePath(path);
        for (int i = 0; i < SourceDependencies.Count; i++)
        {
            if (PathsMatch(SourceDependencies[i], path, resolved))
                return true;
        }

        if (Description.Definitions is { Length: > 0 } defs)
        {
            for (int i = 0; i < defs.Length; i++)
            {
                if (defs[i].File is { Length: > 0 } defFile && PathsMatch(defFile, path, resolved))
                    return true;
            }
        }

        return false;
    }

    private static bool PathsMatch(string candidate, string query, string resolvedQuery)
    {
        if (Horizon.Core.Platform.PlatformPaths.Same(candidate, query) ||
            Horizon.Core.Platform.PlatformPaths.Same(candidate, resolvedQuery) ||
            Horizon.Core.Platform.PlatformPaths.Same(ContentFiles.ResolvePath(candidate), resolvedQuery))
            return true;

        string normCandidate = candidate.Replace('\\', '/').TrimStart('/');
        string normQuery = query.Replace('\\', '/').TrimStart('/');
        StringComparison cmp = OperatingSystem.IsLinux() ? StringComparison.Ordinal : StringComparison.OrdinalIgnoreCase;
        return normCandidate.EndsWith("/" + normQuery, cmp) || normQuery.EndsWith("/" + normCandidate, cmp);
    }

    /// <summary>
    /// Recompiles this shader fresh from disk (bypassing the shader cache and pack) and swaps its Vulkan modules
    /// and <see cref="Params"/> layout in-place on the render thread, retiring old modules safely. On failure,
    /// keeps the previous valid shader intact and returns structured <paramref name="diagnostics"/>.
    /// </summary>
    public bool TryReload(out IReadOnlyList<ShaderDiagnostic> diagnostics)
    {
        if (device is null || !IsValid || Description.Definitions is not { Length: > 0 })
        {
            diagnostics = [new ShaderDiagnostic(Name ?? "shader", 0, 0, "Shader has no reloadable source description.")];
            return false;
        }

        CompiledShader? compiled = ShaderCompiler.CompileForReload(Description, Name ?? "shader", out diagnostics);
        if (compiled is null)
            return false;

        try
        {
            var (stages, isCompute, workGroupSize, usesSeparateSamplers) = BuildStages(device, compiled);
            device.SwapShaderModules(
                this,
                stages,
                compiled.Params,
                [.. compiled.Dependencies],
                isCompute,
                workGroupSize,
                usesSeparateSamplers);
            return true;
        }
        catch (Exception ex)
        {
            diagnostics = [new ShaderDiagnostic(Name ?? "shader", 0, 0, ex.Message)];
            return false;
        }
    }

    internal void ApplyReloadedState(
        List<Stage> stages,
        UniformBlockLayout paramsLayout,
        IReadOnlyList<string> dependencies,
        bool isCompute,
        uint[] workGroupSize,
        bool usesSeparateSamplers)
    {
        Modules.Clear();
        Modules.AddRange(stages);
        Params = paramsLayout;
        SourceDependencies = dependencies;
        IsCompute = isCompute;
        WorkGroupSize = workGroupSize;
        UsesSeparateSamplers = usesSeparateSamplers;
        ComputePipeline = default;
        Generation++;
    }

    /// <summary>Compiles a program the way a description says. What the asset manager calls.</summary>
    internal static bool TryCreate(in ShaderDescription description, out AssetCreationResult<Shader> result)
    {
        string name = description.Definitions.Length > 0 ? Path.GetFileNameWithoutExtension(description.Definitions[^1].File ?? "shader") : "shader";
        CompiledShader? compiled = ShaderCompiler.Compile(description, name, out string error);

        if (compiled is null)
        {
            result = new AssetCreationResult<Shader> { Asset = Invalid, Message = $"[ShaderCompiler] {name} didn't compile:\n{error}", Status = AssetCreationStatus.Failed };
            return false;
        }

        result = new AssetCreationResult<Shader> { Asset = new Shader(GraphicsDevice.Current, compiled, description, name), Status = AssetCreationStatus.Success, Message = string.Empty };
        return true;
    }

    /// <summary>
    /// Helper method to scan a SPIR-V module's OpDecorate section (before the first OpFunction) to see whether it
    /// declares any binding in set 1's separate-sampler range (12..19). Runs once at shader load.
    /// </summary>
    internal static bool UsesSeparateSamplersInSpirv(ReadOnlySpan<byte> spirv)
    {
        const uint SPIRV_MAGIC = 0x07230203u;
        const uint OP_FUNCTION = 54u;
        const uint OP_DECORATE = 71u;
        const uint DECORATION_BINDING = 33u;
        const uint DECORATION_DESCRIPTOR_SET = 34u;

        if (spirv.Length < 20 || (spirv.Length & 3) != 0)
            return true;

        if (BinaryPrimitives.ReadUInt32LittleEndian(spirv) != SPIRV_MAGIC)
            return true;

        Span<uint> set1Inline = stackalloc uint[64];
        Span<uint> samplerInline = stackalloc uint[64];
        int set1Count = 0;
        int samplerCount = 0;
        HashSet<uint>? set1Overflow = null;
        HashSet<uint>? samplerOverflow = null;

        int offset = 20;
        while (offset + 4 <= spirv.Length)
        {
            uint header = BinaryPrimitives.ReadUInt32LittleEndian(spirv.Slice(offset, 4));
            uint wordCount = header >> 16;
            uint opcode = header & 0xFFFFu;
            if (wordCount == 0 || offset + (int)(wordCount * 4) > spirv.Length)
                break;

            // All OpDecorate instructions precede OpFunction in valid SPIR-V
            if (opcode == OP_FUNCTION)
                break;

            if (opcode == OP_DECORATE && wordCount >= 4)
            {
                uint targetId = BinaryPrimitives.ReadUInt32LittleEndian(spirv.Slice(offset + 4, 4));
                uint decoration = BinaryPrimitives.ReadUInt32LittleEndian(spirv.Slice(offset + 8, 4));
                uint value = BinaryPrimitives.ReadUInt32LittleEndian(spirv.Slice(offset + 12, 4));

                if (decoration == DECORATION_DESCRIPTOR_SET && value == 1u)
                {
                    if (ContainsId(samplerInline, samplerCount, samplerOverflow, targetId))
                        return true;
                    AddId(set1Inline, ref set1Count, ref set1Overflow, targetId);
                }
                else if (decoration == DECORATION_BINDING
                    && value >= DescriptorLayouts.FIRST_SAMPLER_BINDING
                    && value < DescriptorLayouts.FIRST_SAMPLER_BINDING + ShaderPreprocessor.SAMPLER_BINDINGS)
                {
                    if (ContainsId(set1Inline, set1Count, set1Overflow, targetId))
                        return true;
                    AddId(samplerInline, ref samplerCount, ref samplerOverflow, targetId);
                }
            }

            offset += (int)(wordCount * 4);
        }

        return false;

        static bool ContainsId(ReadOnlySpan<uint> inline, int count, HashSet<uint>? overflow, uint id)
        {
            for (int i = 0; i < count; i++)
            {
                if (inline[i] == id) return true;
            }
            return overflow is not null && overflow.Contains(id);
        }

        static void AddId(Span<uint> inline, ref int count, ref HashSet<uint>? overflow, uint id)
        {
            for (int i = 0; i < count; i++)
            {
                if (inline[i] == id) return;
            }
            if (count < inline.Length)
                inline[count++] = id;
            else
                (overflow ??= []).Add(id);
        }
    }

    protected override void DestroyCore() => device?.DestroyShader(this);
}
