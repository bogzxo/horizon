using System.Text.RegularExpressions;
using System.Xml.Linq;

namespace Horizon.HotReload.Reloader;

/// <summary>
/// Lightweight MSBuild <c>.csproj</c> + <c>&lt;ProjectReference&gt;</c> inspector for EnC hot reload.
/// Evaluates properties, conditions, <c>EnableDefaultCompileItems</c>, explicit
/// <c>&lt;Compile Include/Exclude/Remove&gt;</c> globs, and <c>&lt;ImplicitUsings&gt;</c> so multi-project
/// solutions (e.g. an entry exe referencing a shared <c>.Game</c> class library) map each source file
/// to its owning compiled assembly cleanly.
/// </summary>
internal sealed partial class CsprojProjectLoader
{
    public sealed record ProjectTarget(
        string CsprojPath,
        string ProjectDir,
        string AssemblyName,
        bool IsExecutable,
        bool ImplicitUsings,
        bool NullableEnabled,
        bool AllowUnsafe,
        string LangVersion,
        string[] DefineConstants,
        string[] SourceFiles,
        string[] ProjectReferences);

    private static readonly char[] Semicolon = [';'];

    [GeneratedRegex(@"\$\(([A-Za-z_][A-Za-z0-9_]*)\)")]
    private static partial Regex PropertyTokenRegex();

    [GeneratedRegex(@"^\s*'?([^'=!<>\s]+)'?\s*(==|!=)\s*'([^']*)'\s*$")]
    private static partial Regex SimpleConditionRegex();

    public static List<ProjectTarget> LoadGraph(string entryCsprojPath, string configuration = "Debug", string platform = "AnyCPU")
    {
        var results = new List<ProjectTarget>();
        var visited = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var queue = new Queue<string>();

        string fullEntry = NormalizePath(Path.GetFullPath(entryCsprojPath));
        if (File.Exists(fullEntry))
        {
            visited.Add(fullEntry);
            queue.Enqueue(fullEntry);
        }

        while (queue.Count > 0)
        {
            string csproj = queue.Dequeue();
            ProjectTarget? target = ParseProject(csproj, configuration, platform);
            if (target is null)
                continue;

            results.Add(target);
            for (int i = 0; i < target.ProjectReferences.Length; i++)
            {
                string refCsproj = NormalizePath(target.ProjectReferences[i]);
                if (File.Exists(refCsproj) && visited.Add(refCsproj))
                    queue.Enqueue(refCsproj);
            }
        }

        return results;
    }

    public static string? FindMatchingCsprojForAssembly(string assemblyPath, string assemblyName)
    {
        string? dir = Path.GetDirectoryName(Path.GetFullPath(assemblyPath));
        if (string.IsNullOrEmpty(dir))
            return null;

        string configuration = InferConfigurationFromPath(assemblyPath);
        string expectedName = assemblyName + ".csproj";

        DirectoryInfo? cur = new(dir);
        for (int depth = 0; depth < 6 && cur is not null; depth++, cur = cur.Parent)
        {
            string direct = Path.Combine(cur.FullName, expectedName);
            if (File.Exists(direct))
                return direct;

            try
            {
                foreach (string candidate in Directory.EnumerateFiles(cur.FullName, "*.csproj", SearchOption.TopDirectoryOnly))
                {
                    ProjectTarget? parsed = ParseProject(candidate, configuration, "AnyCPU");
                    if (parsed is not null && string.Equals(parsed.AssemblyName, assemblyName, StringComparison.OrdinalIgnoreCase))
                        return candidate;
                }
            }
            catch
            {
                // Ignore directory permission errors while probing upward.
            }
        }

        return null;
    }

    public static string InferConfigurationFromPath(string assemblyPath)
    {
        string norm = assemblyPath.Replace('\\', '/');
        if (norm.Contains("/Release/", StringComparison.OrdinalIgnoreCase))
            return "Release";
        return "Debug";
    }

    private static ProjectTarget? ParseProject(string csprojPath, string configuration, string platform)
    {
        try
        {
            string fullPath = Path.GetFullPath(csprojPath);
            string projectDir = Path.GetDirectoryName(fullPath) ?? Directory.GetCurrentDirectory();
            string projectDirWithSep = projectDir.EndsWith(Path.DirectorySeparatorChar)
                ? projectDir
                : projectDir + Path.DirectorySeparatorChar;

            var props = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase)
            {
                ["MSBuildThisFileDirectory"] = projectDirWithSep,
                ["MSBuildProjectDirectory"] = projectDirWithSep,
                ["MSBuildProjectName"] = Path.GetFileNameWithoutExtension(fullPath),
                ["Configuration"] = configuration,
                ["Platform"] = platform,
                ["TargetFramework"] = $"net{Environment.Version.Major}.{Environment.Version.Minor}",
            };

            // Seed inherited Directory.Build.props values along ancestor directories (outermost -> innermost).
            foreach (string buildProps in FindAncestorFiles(projectDir, "Directory.Build.props"))
                ApplyPropertyGroups(XDocument.Load(buildProps), props);

            XDocument doc = XDocument.Load(fullPath);
            ApplyPropertyGroups(doc, props);

            string assemblyName = GetProp(props, "AssemblyName") is { Length: > 0 } explicitName
                ? explicitName
                : Path.GetFileNameWithoutExtension(fullPath);

            string outputType = GetProp(props, "OutputType") ?? "Library";
            bool isExe = outputType.Equals("Exe", StringComparison.OrdinalIgnoreCase)
                || outputType.Equals("WinExe", StringComparison.OrdinalIgnoreCase);

            bool implicitUsings = IsEnabled(GetProp(props, "ImplicitUsings"));
            bool nullable = !string.Equals(GetProp(props, "Nullable"), "disable", StringComparison.OrdinalIgnoreCase);
            bool allowUnsafe = IsEnabled(GetProp(props, "AllowUnsafeBlocks"));
            string langVersion = GetProp(props, "LangVersion") ?? "preview";
            bool enableDefaultCompile = !string.Equals(GetProp(props, "EnableDefaultCompileItems"), "false", StringComparison.OrdinalIgnoreCase);

            string[] defines = (GetProp(props, "DefineConstants") ?? string.Empty)
                .Split(Semicolon, StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);

            var includedFiles = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            var excludedGlobs = new List<string>();
            var projectRefs = new List<string>();

            if (enableDefaultCompile)
                ExpandGlobInto(projectDir, "**/*.cs", projectDir, excludedDefault: true, includedFiles);

            if (doc.Root is not null)
            {
                foreach (XElement itemGroup in doc.Root.Elements().Where(e => e.Name.LocalName == "ItemGroup"))
                {
                    if (!EvaluateCondition(itemGroup.Attribute("Condition")?.Value, props))
                        continue;

                    foreach (XElement item in itemGroup.Elements())
                    {
                        if (!EvaluateCondition(item.Attribute("Condition")?.Value, props))
                            continue;

                        string local = item.Name.LocalName;
                        if (local == "Compile")
                        {
                            string? inc = item.Attribute("Include")?.Value;
                            string? exc = item.Attribute("Exclude")?.Value;
                            string? rem = item.Attribute("Remove")?.Value;

                            var perItemExcludes = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                            if (!string.IsNullOrWhiteSpace(exc))
                            {
                                foreach (string pattern in SplitSemi(ExpandProperties(exc, props)))
                                {
                                    excludedGlobs.Add(pattern);
                                    ExpandGlobInto(projectDir, pattern, projectDir, excludedDefault: false, perItemExcludes);
                                }
                            }

                            if (!string.IsNullOrWhiteSpace(inc))
                            {
                                foreach (string pattern in SplitSemi(ExpandProperties(inc, props)))
                                {
                                    var matched = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                                    ExpandGlobInto(projectDir, pattern, projectDir, excludedDefault: false, matched);
                                    foreach (string file in matched)
                                    {
                                        if (!perItemExcludes.Contains(file))
                                            includedFiles.Add(file);
                                    }
                                }
                            }

                            if (!string.IsNullOrWhiteSpace(rem))
                            {
                                foreach (string pattern in SplitSemi(ExpandProperties(rem, props)))
                                    excludedGlobs.Add(pattern);
                            }
                        }
                        else if (local == "DefaultItemExcludes")
                        {
                            // Ignored for explicit compile items; obj/bin excluded below.
                        }
                        else if (local == "ProjectReference")
                        {
                            string? inc = item.Attribute("Include")?.Value;
                            if (!string.IsNullOrWhiteSpace(inc))
                            {
                                string expanded = ExpandProperties(inc, props);
                                string refFull = Path.GetFullPath(Path.Combine(projectDir, expanded));
                                projectRefs.Add(NormalizePath(refFull));
                            }
                        }
                    }
                }
            }

            if (excludedGlobs.Count > 0)
            {
                var removedFiles = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                for (int i = 0; i < excludedGlobs.Count; i++)
                    ExpandGlobInto(projectDir, excludedGlobs[i], projectDir, excludedDefault: false, removedFiles);
                includedFiles.ExceptWith(removedFiles);
            }

            string[] sortedSources = [.. includedFiles.OrderBy(static p => p, StringComparer.OrdinalIgnoreCase)];
            return new ProjectTarget(
                NormalizePath(fullPath),
                NormalizePath(projectDir),
                assemblyName,
                isExe,
                implicitUsings,
                nullable,
                allowUnsafe,
                langVersion,
                defines,
                sortedSources,
                [.. projectRefs]);
        }
        catch
        {
            return null;
        }
    }

    private static List<string> FindAncestorFiles(string startDir, string fileName)
    {
        var found = new List<string>();
        DirectoryInfo? cur = new(startDir);
        while (cur is not null)
        {
            string candidate = Path.Combine(cur.FullName, fileName);
            if (File.Exists(candidate))
                found.Add(candidate);
            cur = cur.Parent;
        }
        found.Reverse();
        return found;
    }

    private static void ApplyPropertyGroups(XDocument doc, Dictionary<string, string> props)
    {
        if (doc.Root is null)
            return;

        foreach (XElement group in doc.Root.Elements().Where(e => e.Name.LocalName == "PropertyGroup"))
        {
            if (!EvaluateCondition(group.Attribute("Condition")?.Value, props))
                continue;

            foreach (XElement prop in group.Elements())
            {
                if (!EvaluateCondition(prop.Attribute("Condition")?.Value, props))
                    continue;

                props[prop.Name.LocalName] = ExpandProperties(prop.Value.Trim(), props);
            }
        }
    }

    private static string? GetProp(Dictionary<string, string> props, string name) =>
        props.TryGetValue(name, out string? v) && v.Length > 0 ? v : null;

    private static bool IsEnabled(string? value) =>
        string.Equals(value, "enable", StringComparison.OrdinalIgnoreCase)
        || string.Equals(value, "true", StringComparison.OrdinalIgnoreCase);

    private static string ExpandProperties(string input, Dictionary<string, string> props)
    {
        if (!input.Contains("$(", StringComparison.Ordinal))
            return input;

        return PropertyTokenRegex().Replace(input, match =>
        {
            string key = match.Groups[1].Value;
            return props.TryGetValue(key, out string? value) ? value : string.Empty;
        });
    }

    private static bool EvaluateCondition(string? condition, Dictionary<string, string> props)
    {
        if (string.IsNullOrWhiteSpace(condition))
            return true;

        string expanded = ExpandProperties(condition.Trim(), props);
        Match m = SimpleConditionRegex().Match(expanded);
        if (!m.Success)
            return false;

        string lhs = m.Groups[1].Value;
        string op = m.Groups[2].Value;
        string rhs = m.Groups[3].Value;
        bool eq = string.Equals(lhs, rhs, StringComparison.OrdinalIgnoreCase);
        return op == "==" ? eq : !eq;
    }

    private static IEnumerable<string> SplitSemi(string value) =>
        value.Split(Semicolon, StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);

    private static void ExpandGlobInto(string projectDir, string rawPattern, string baseDir, bool excludedDefault, HashSet<string> target)
    {
        string pattern = rawPattern.Trim().Replace('\\', '/');
        if (pattern.Length == 0)
            return;

        // Fast literal path without wildcards
        if (!pattern.Contains('*') && !pattern.Contains('?'))
        {
            string combined = Path.IsPathRooted(pattern) ? pattern : Path.Combine(baseDir, pattern);
            string full = NormalizePath(Path.GetFullPath(combined));
            if (File.Exists(full))
                target.Add(full);
            return;
        }

        // Split into fixed search root before the first wildcard + relative pattern suffix
        string combinedPat = Path.IsPathRooted(pattern)
            ? pattern
            : NormalizePath(Path.Combine(baseDir, pattern));
        string normRoot = ResolveWildcardSearchRoot(combinedPat, projectDir);
        if (!Directory.Exists(normRoot))
            return;

        // Convert glob pattern into regex on normalized paths
        string fullNormPattern = NormalizeGlobPath(combinedPat);
        Regex globRegex = GlobToRegex(fullNormPattern);

        try
        {
            foreach (string file in Directory.EnumerateFiles(normRoot, "*.cs", SearchOption.AllDirectories))
            {
                string normFile = NormalizePath(Path.GetFullPath(file));
                if (excludedDefault && IsObjOrBin(normFile, projectDir))
                    continue;

                if (globRegex.IsMatch(normFile))
                    target.Add(normFile);
            }
        }
        catch
        {
            // Ignore unreadable directories during glob scan.
        }
    }

    private static string ResolveWildcardSearchRoot(string normPattern, string fallbackDir)
    {
        int wild = normPattern.IndexOfAny(['*', '?']);
        string prefix = wild >= 0 ? normPattern[..wild] : normPattern;
        int lastSlash = prefix.LastIndexOf('/');
        string dirPart = lastSlash >= 0 ? prefix[..lastSlash] : fallbackDir;
        if (dirPart.Length == 0)
            dirPart = fallbackDir;

        try
        {
            return Path.GetFullPath(dirPart);
        }
        catch
        {
            return fallbackDir;
        }
    }

    private static string NormalizeGlobPath(string path)
    {
        // Collapse any '/../' segments cleanly without throwing on wildcards
        string p = path.Replace('\\', '/');
        string[] raw = p.Split('/', StringSplitOptions.RemoveEmptyEntries);
        var stack = new List<string>(raw.Length);
        bool unc = p.StartsWith("//", StringComparison.Ordinal);
        bool unixRoot = !unc && p.StartsWith("/", StringComparison.Ordinal);

        for (int i = 0; i < raw.Length; i++)
        {
            string seg = raw[i];
            if (seg == ".")
                continue;
            if (seg == ".." && stack.Count > 0 && stack[^1] != ".." && !stack[^1].EndsWith(':'))
            {
                stack.RemoveAt(stack.Count - 1);
                continue;
            }
            stack.Add(seg);
        }

        string joined = string.Join('/', stack);
        if (unc) return "//" + joined;
        if (unixRoot) return "/" + joined;
        return joined;
    }

    private static Regex GlobToRegex(string normGlob)
    {
        // Support trailing folder globs like ".../Fighter2D.Tests/**" matching any file underneath
        var sb = new System.Text.StringBuilder("^");
        for (int i = 0; i < normGlob.Length; i++)
        {
            char c = normGlob[i];
            if (c == '*')
            {
                if (i + 1 < normGlob.Length && normGlob[i + 1] == '*')
                {
                    if (i + 2 < normGlob.Length && normGlob[i + 2] == '/')
                    {
                        sb.Append("(?:.*/)?");
                        i += 2;
                    }
                    else
                    {
                        sb.Append(".*");
                        i++;
                    }
                }
                else
                {
                    sb.Append("[^/]*");
                }
            }
            else if (c == '?')
            {
                sb.Append("[^/]");
            }
            else
            {
                sb.Append(Regex.Escape(c.ToString()));
            }
        }
        sb.Append('$');
        return new Regex(sb.ToString(), RegexOptions.IgnoreCase | RegexOptions.CultureInvariant);
    }

    private static bool IsObjOrBin(string normFile, string projectDir)
    {
        string normProj = NormalizePath(Path.GetFullPath(projectDir)).TrimEnd('/') + '/';
        if (!normFile.StartsWith(normProj, StringComparison.OrdinalIgnoreCase))
            return false;

        string rel = normFile[normProj.Length..];
        return rel.StartsWith("obj/", StringComparison.OrdinalIgnoreCase)
            || rel.StartsWith("bin/", StringComparison.OrdinalIgnoreCase)
            || rel.Contains("/obj/", StringComparison.OrdinalIgnoreCase)
            || rel.Contains("/bin/", StringComparison.OrdinalIgnoreCase);
    }

    private static string NormalizePath(string path) => path.Replace('\\', '/');
}
