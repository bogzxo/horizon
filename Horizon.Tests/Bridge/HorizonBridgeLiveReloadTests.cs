using System.Numerics;
using System.Reflection;
using System.Text;

using Horizon.Audio;
using Horizon.Content;
using Horizon.Engine;
using Horizon.Graphics;
using Horizon.HIDL.Parsing;
using Horizon.UI;

namespace Horizon.Tests.Bridge;

public class HorizonBridgeLiveReloadTests
{
    [Fact]
    public void Technique_preserves_matching_uniforms_across_shader_generation_reload()
    {
        var layoutV0 = UniformBlockLayout.FromMembers(
        [
            new UniformBlockLayout.Member("uTint", "float4", Offset: 0, Size: 16, ArrayLength: 0, ArrayStride: 0),
            new UniformBlockLayout.Member("uExposure", "float", Offset: 16, Size: 4, ArrayLength: 0, ArrayStride: 0),
            new UniformBlockLayout.Member("uRemoved", "float", Offset: 20, Size: 4, ArrayLength: 0, ArrayStride: 0),
            new UniformBlockLayout.Member("uOffsets", "array", Offset: 32, Size: 8, ArrayLength: 2, ArrayStride: 16)
        ]);

        var shader = new Shader(layoutV0, "test_shader");
        var technique = new Technique(shader);
        technique.SetUniform("uTint", new Vector4(0.25f, 0.5f, 0.75f, 1.0f));
        technique.SetUniform("uExposure", 2.75f);
        technique.SetUniform("uRemoved", 9.0f);
        technique.SetUniform("uOffsets", [new Vector2(1.0f, 2.0f), new Vector2(3.0f, 4.0f)]);

        // Simulated reload reorders members, adds uNew, drops uRemoved, and grows uOffsets
        var layoutV1 = UniformBlockLayout.FromMembers(
        [
            new UniformBlockLayout.Member("uExposure", "float", Offset: 0, Size: 4, ArrayLength: 0, ArrayStride: 0),
            new UniformBlockLayout.Member("uNew", "float", Offset: 4, Size: 4, ArrayLength: 0, ArrayStride: 0),
            new UniformBlockLayout.Member("uTint", "float4", Offset: 16, Size: 16, ArrayLength: 0, ArrayStride: 0),
            new UniformBlockLayout.Member("uOffsets", "array", Offset: 32, Size: 8, ArrayLength: 3, ArrayStride: 16)
        ]);

        shader.BumpTestGeneration(layoutV1);

        Assert.True(technique.TryReadUniform("uExposure", out float exposure));
        Assert.Equal(2.75f, exposure);
        Assert.True(technique.TryReadUniform("uTint", out Vector4 tint));
        Assert.Equal(new Vector4(0.25f, 0.5f, 0.75f, 1.0f), tint);
        Assert.True(technique.TryReadUniform("uNew", out float added));
        Assert.Equal(0.0f, added);
        Assert.False(technique.TryReadUniform<float>("uRemoved", out _));
        Assert.True(technique.TryReadUniform("uOffsets", out Vector2 firstOffset));
        Assert.Equal(new Vector2(1.0f, 2.0f), firstOffset);
    }

    [Fact]
    public void ShaderPreprocessor_tracks_root_and_include_dependencies()
    {
        var files = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase)
        {
            ["shaders/test/main.slang"] = """
                #include <common/shared.slang>
                #include "helper.slang"
                [shader("fragment")] float4 fsMain() : SV_Target0 { return float4(1, 1, 1, 1); }
                """,
            ["shaders/test/helper.slang"] = "float helperFn() { return 1.0; }",
            ["shaders/common/shared.slang"] = "float sharedFn() { return 2.0; }"
        };

        var content = new MemoryContentFiles(files);
        using var preprocessor = new ShaderPreprocessor(content, bindlessCapacity: 256, recordInputs: false);
        string preprocessed = preprocessor.ProcessFile("shaders/test/main.slang");

        Assert.Contains("helperFn", preprocessed);
        Assert.Contains("sharedFn", preprocessed);
        Assert.Equal(3, preprocessor.DependencyPaths.Count);
        Assert.Contains("shaders/test/main.slang", preprocessor.DependencyPaths);
        Assert.Contains("shaders/test/helper.slang", preprocessor.DependencyPaths);
        Assert.Contains("shaders/common/shared.slang", preprocessor.DependencyPaths);
    }

    [Fact]
    public void ShaderCompiler_ParseDiagnostics_extracts_file_line_and_column()
    {
        var desc = ShaderDescription.Screen("shaders/post/blur.slang");
        string rawError = """
            shaders/post/blur.slang(17,5): error 30015: undefined identifier 'foo'
            shaders/post/blur.slang(22): warning 30001: unused variable
            plain failure line
            """;

        IReadOnlyList<ShaderDiagnostic> diags = ShaderCompiler.ParseDiagnostics(rawError, desc);
        Assert.Equal(3, diags.Count);
        Assert.Equal(new ShaderDiagnostic("shaders/post/blur.slang", 17, 5, "error 30015: undefined identifier 'foo'"), diags[0]);
        Assert.Equal(new ShaderDiagnostic("shaders/post/blur.slang", 22, 0, "warning 30001: unused variable"), diags[1]);
        Assert.Equal(new ShaderDiagnostic("shaders/post/blur.slang", 0, 0, "plain failure line"), diags[2]);
    }

    [Fact]
    public void ContentFiles_NotifyReloaded_invalidates_UILayout_and_Sound_caches()
    {
        string tempDir = Path.Combine(Path.GetTempPath(), $"hz_reload_{Guid.NewGuid():N}");
        Directory.CreateDirectory(tempDir);
        string horPath = Path.Combine(tempDir, "test_layout.hor");
        string wavPath = Path.Combine(tempDir, "beep.wav");

        try
        {
            // 1. UILayout reload via ContentFiles.NotifyReloaded (ModuleInitializer in Horizon.UI hooks UILayout.Forget)
            using var compositor = new UICompositor(new Camera2D(new Vector2(800, 600)));
            _ = compositor.CreateModule();

            MethodInfo compile = typeof(UILayout).GetMethod("Compile", BindingFlags.NonPublic | BindingFlags.Static)!;
            File.WriteAllText(horPath, "let a = 1\n");
            var first = (ProgramStatement)compile.Invoke(null, [horPath])!;
            Assert.Single(first.Body);

            // Rewrite within RECHECK_MS (1s): cached without NotifyReloaded, invalidated with it
            File.WriteAllText(horPath, "let a = 1\nlet b = 2\n");
            var stillCached = (ProgramStatement)compile.Invoke(null, [horPath])!;
            Assert.Same(first, stillCached);

            ContentFiles.NotifyReloaded(horPath);

            var reloaded = (ProgramStatement)compile.Invoke(null, [horPath])!;
            Assert.NotSame(first, reloaded);
            Assert.Equal(2, reloaded.Body.Count);
            UILayout.Forget(horPath);

            // 2. Sound.Invalidate clears cached sound
            File.WriteAllBytes(wavPath, BuildSilentPcmWav(sampleCount: 16));
            Sound? s1 = Sound.Load(wavPath);
            Assert.NotNull(s1);
            Assert.Equal(16, s1!.Frames);

            File.WriteAllBytes(wavPath, BuildSilentPcmWav(sampleCount: 32));
            Assert.True(Sound.Invalidate(wavPath));
            Sound? s2 = Sound.Load(wavPath);
            Assert.NotNull(s2);
            Assert.Equal(32, s2!.Frames);
        }
        finally
        {
            if (Directory.Exists(tempDir))
                Directory.Delete(tempDir, recursive: true);
        }
    }

    private static byte[] BuildSilentPcmWav(int sampleCount)
    {
        int dataBytes = sampleCount * 4; // stereo 16-bit
        using var ms = new MemoryStream();
        using var bw = new BinaryWriter(ms, Encoding.ASCII);
        bw.Write("RIFF"u8);
        bw.Write(36 + dataBytes);
        bw.Write("WAVE"u8);
        bw.Write("fmt "u8);
        bw.Write(16);
        bw.Write((short)1); // PCM
        bw.Write((short)2); // stereo
        bw.Write(48000);
        bw.Write(48000 * 4);
        bw.Write((short)4);
        bw.Write((short)16);
        bw.Write("data"u8);
        bw.Write(dataBytes);
        bw.Write(new byte[dataBytes]);
        return ms.ToArray();
    }

    private sealed class MemoryContentFiles(Dictionary<string, string> files) : IContentFiles
    {
        private readonly Dictionary<string, string> files = Normalize(files);

        private static Dictionary<string, string> Normalize(Dictionary<string, string> src)
        {
            var map = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            foreach (var (k, v) in src)
                map[k.Replace('\\', '/')] = v;
            return map;
        }

        public bool Exists(string path) => files.ContainsKey(path.Replace('\\', '/'));
        public bool DirectoryExists(string path) => true;
        public string ResolvePath(string path) => path.Replace('\\', '/');
        public DateTime GetLastWriteTimeUtc(string path) => DateTime.UtcNow;
        public Stream OpenRead(string path) => new MemoryStream(Encoding.UTF8.GetBytes(files[path.Replace('\\', '/')]));
        public IEnumerable<string> EnumerateFiles(string directory, string pattern = "*", SearchOption search = SearchOption.TopDirectoryOnly) => [];
        public IEnumerable<string> EnumerateDirectories(string directory) => [];
    }
}
