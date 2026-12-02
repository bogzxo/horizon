using Horizon.HIDL;
using Horizon.HIDL.Runtime;
using Horizon.Platform;

namespace Horizon.UI.Components;

/// <summary>
/// Hex's settings file, settings.hor, a <c>settings</c> object with one section each for the terminal (Dusk and Dawn's
/// terminal page), the editor (Dawn) and the extensions. Each program reads and writes only its own section. The file is
/// read again just before a write so the other sections keep their current values, and Dawn and Dusk running at once
/// don't overwrite each other. Every terminal key gets its help comment whoever writes. A legacy file with the
/// terminal's keys at the top level is read as the terminal section and written in sections on the next save.
/// </summary>
public static class SettingsSections
{
    public const string TERMINAL = "terminal", EDITOR = "editor", EXTENSIONS = "extensions";

    private static readonly string[] Order = [TERMINAL, EDITOR, EXTENSIONS];

    /// <summary>Reads the complete file, allowing a concurrent save to replace it.</summary>
    public static string ReadFileText(string path) => FileAccessRetry.Run(() => PlatformStorage.ReadAllText(path), retryMissing: true);

    /// <summary>Atomically saves settings through the host's storage, retrying temporary sharing conflicts.</summary>
    public static void SaveFileText(string path, string text)
    {
        if (File.Exists(path) && new FileInfo(path).ResolveLinkTarget(true) is { } linked)
            path = linked.FullName;
        FileAccessRetry.Run(() => PlatformStorage.WriteAllText(path, text));
    }

    /// <summary>The settings object a file declares, null for a file that isn't there or doesn't read.</summary>
    public static Dictionary<string, IRuntimeValue>? Read(string? path) => TryRead(path, out _);

    /// <summary>
    /// The settings object a file declares, null for a file that isn't there or doesn't read. One that doesn't read says
    /// why in <paramref name="error"/>, what HIDL said with the line it's on, a file that isn't there says nothing.
    /// </summary>
    public static Dictionary<string, IRuntimeValue>? TryRead(string? path, out string? error)
    {
        error = null;
        if (path is null)
            return null;
        try
        {
            return ReadText(ReadFileText(path));
        }
        catch (Exception missing) when (missing is FileNotFoundException or DirectoryNotFoundException)
        {
            return null;
        }
        catch (Exception e)
        {
            error = e.Message;
            return null;
        }
    }

    /// <summary>
    /// The settings object of a file's text. Throws a <see cref="SettingsReadException"/> when it doesn't declare one,
    /// with the line and column HIDL said when there's one. A file without the <c>settings</c> object round it is read too,
    /// one that declares <c>let editor = { ... }</c> (or terminal, or extensions) at the top, or that is only the inside of
    /// the object, the editor section in its braces and nothing round it. It's written back with the object round it.
    /// </summary>
    public static Dictionary<string, IRuntimeValue> ReadText(string text)
    {
        HIDLRuntime runtime = new() { Output = null };
        try
        {
            runtime.Run(text);
        }
        catch (Exception e)
        {
            // What it says is about the file as it is, not the one with the object put round it
            return Unwrapped(text) ?? throw Placed(e);
        }

        if (runtime.UserScope.Lookup("settings") is ObjectValue settings)
            return settings.Properties;

        // The sections declared at the top without the object round them
        var loose = new Dictionary<string, IRuntimeValue>(StringComparer.Ordinal);
        foreach (string name in Order)
        {
            if (runtime.UserScope.Variables.TryGetValue(name, out IRuntimeValue? declared) && declared is ObjectValue section)
                loose[name] = section;
        }

        if (loose.Count > 0)
            return loose;
        return Unwrapped(text) ?? throw new SettingsReadException(Missing, 0, 0);
    }

    /// <summary>
    /// What's said when a file declares no settings at all, the skeleton it needs written the way the file is. A program
    /// sets its own (Hex has it in its strings), this is what the engine says by itself.
    /// </summary>
    public static string Missing { get; set; } = "it has to declare settings with an editor section, like let settings = { editor: { tab_size: 4 } };";

    // The text read as the inside of the settings object, null when that doesn't read either or has none of the sections
    private static Dictionary<string, IRuntimeValue>? Unwrapped(string text)
    {
        HIDLRuntime runtime = new() { Output = null };
        try
        {
            runtime.Run("let settings = {\n" + text + "\n};");
        }
        catch (Exception)
        {
            return null;
        }

        return runtime.UserScope.Lookup("settings") is ObjectValue settings && IsSectioned(settings.Properties) ? settings.Properties : null;
    }

    // What went wrong with where it went wrong, when HIDL knows
    private static SettingsReadException Placed(Exception e) => e switch
    {
        SettingsReadException already => already,
        Horizon.HIDL.Parsing.ParseException parse => new SettingsReadException(e.Message, parse.Line, parse.Col),
        HidlRuntimeException run => new SettingsReadException(e.Message, run.Line, run.Column),
        _ => new SettingsReadException(e.Message, 0, 0)
    };

    /// <summary>Whether a settings object is in sections, rather than the terminal's keys at the top as before.</summary>
    public static bool IsSectioned(Dictionary<string, IRuntimeValue> settings) =>
        Array.Exists(Order, name => settings.TryGetValue(name, out IRuntimeValue? value) && value is ObjectValue);

    /// <summary>A section of a settings object, the whole of an old one for the terminal's, empty when it isn't there.</summary>
    public static Dictionary<string, IRuntimeValue> Section(Dictionary<string, IRuntimeValue> settings, string name)
    {
        if (settings.TryGetValue(name, out IRuntimeValue? value) && value is ObjectValue section)
            return section.Properties;
        if (name == TERMINAL && !IsSectioned(settings))
            return settings;
        return new Dictionary<string, IRuntimeValue>(StringComparer.Ordinal);
    }

    /// <summary>
    /// The file's text with these sections written as given and the rest as the file at <paramref name="path"/> has them
    /// now (none when there is no file).
    /// </summary>
    public static string Write(string? path, params (string Name, HIDLObject Section)[] sections)
    {
        var kept = ReadKeptSections(path);
        var settings = new HIDLObject();
        var written = new HashSet<string>(StringComparer.Ordinal);

        foreach (string name in Order.Concat(Keys(kept)).Concat(sections.Select(section => section.Name)))
        {
            if (!written.Add(name))
                continue;

            int given = Array.FindIndex(sections, section => section.Name == name);
            if (given >= 0)
            {
                settings.Add(name, sections[given].Section, About(name));
                continue;
            }

            Dictionary<string, IRuntimeValue> section = Section(kept, name);
            if (section.Count == 0 && !kept.ContainsKey(name))
                continue;
            settings.Add(name, Commented(name, section), About(name));
        }

        return new HIDLDocument()
            .Comment("Hex's settings for the editor (Dawn) and the terminal (Dusk), one section each. Hex writes this file when a\n" +
                "setting changes in the Settings window and reloads it when it is saved. You can edit it by hand. A missing key\n" +
                "uses its default value.")
            .Define("dusk")
            .Define("hex_settings")
            .Let("settings", settings)
            .Write();
    }

    private static Dictionary<string, IRuntimeValue> ReadKeptSections(string? path)
    {
        if (path is null)
            return [];
        try
        {
            return ReadText(ReadFileText(path));
        }
        catch (Exception error) when (error is SettingsReadException or FileNotFoundException or DirectoryNotFoundException)
        {
            // A missing or malformed file can be recreated. An unreadable file may still contain sections to keep.
            return [];
        }
    }

    // the sections an old or a sectioned file has, an old one's being the terminal's
    private static IEnumerable<string> Keys(Dictionary<string, IRuntimeValue> kept) =>
        IsSectioned(kept) ? kept.Where(pair => pair.Value is ObjectValue).Select(pair => pair.Key) : kept.Count > 0 ? [TERMINAL] : [];

    private static string? About(string section) => section switch
    {
        TERMINAL => "Terminal settings, for Dusk and Dawn's terminal page.",
        EDITOR => "Editor settings, for Dawn.",
        EXTENSIONS => "Extension settings, by extension id.",
        _ => null
    };

    /// <summary>
    /// The help comment for each key, by section, written above the key when the file is saved. The terminal registers
    /// its own (TerminalKinds) because the engine doesn't know them.
    /// </summary>
    public static readonly Dictionary<string, Func<string, string?>> Help = [];

    // a section kept as the file has it, with the help comment written again above each key that has one
    private static HIDLObject Commented(string name, Dictionary<string, IRuntimeValue> section)
    {
        Help.TryGetValue(name, out Func<string, string?>? help);
        var made = new HIDLObject();
        foreach (var (key, value) in section)
            made.Add(key, value, help?.Invoke(key));
        return made;
    }
}

/// <summary>
/// A settings file that doesn't read, what's wrong with it and where, the line and the column from 1 (0 when it's the
/// whole file, one that declares no settings).
/// </summary>
public sealed class SettingsReadException(string message, int line, int column) : Exception(message)
{
    public int Line { get; } = line;
    public int Column { get; } = column;
}
