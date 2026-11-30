using System.Globalization;
using System.Text;

using Horizon.Logging;

namespace Horizon.Platform.Desktop;

/// <summary>
/// The platform report: with <c>HORIZON_PLATFORM_REPORT</c> naming a file, what the Windows integrations found and did,
/// as <c>key=value</c> lines sorted by key, written at start and again whenever a value changes. It's how a tester
/// checks them from outside without moving the pointer or reading the log, so every package adds its keys
/// (<c>os.build</c>, <c>window.hwnd</c>, <c>display.refresh_hz</c>, <c>shell.taskbar</c> and so on). With the variable
/// unset it does nothing and costs nothing. From any thread.
/// </summary>
internal static class Win32Report
{
    /// <summary>The environment variable that names the report's file.</summary>
    public const string Variable = "HORIZON_PLATFORM_REPORT";

    private static readonly Lock Gate = new();
    private static readonly SortedDictionary<string, string> values = new(StringComparer.Ordinal);
    private static string? path = Read();
    private static int writes;
    private static bool pendingWrite;

    /// <summary>Whether there's a report to write, the variable being set.</summary>
    public static bool Enabled => path is not null;

    /// <summary>How many times the file was written, for a test.</summary>
    internal static int Writes => Volatile.Read(ref writes);

    /// <summary>Sets a key and writes the file when the value is new. A key holds no '=' or line break, a value no line break.</summary>
    public static void Set(string key, string value)
    {
        if (path is null)
            return;

        key = CleanKey(key);
        value = CleanValue(value);
        lock (Gate)
        {
            if (!pendingWrite && values.TryGetValue(key, out string? had) && had == value)
                return;

            values[key] = value;
            WriteLocked();
        }
    }

    /// <inheritdoc cref="Set(string, string)"/>
    public static void Set(string key, long value) => Set(key, value.ToString(CultureInfo.InvariantCulture));

    /// <summary>Sets a flag as 1 or 0.</summary>
    public static void Set(string key, bool value) => Set(key, value ? "1" : "0");

    /// <summary>Sets a number with three decimals, 60.000.</summary>
    public static void Set(string key, double value) => Set(key, value.ToString("0.000", CultureInfo.InvariantCulture));

    /// <summary>Adds one to a counting key (a key that isn't there counts from 0).</summary>
    public static void Increment(string key)
    {
        if (path is null)
            return;

        key = CleanKey(key);
        lock (Gate)
        {
            long count = values.TryGetValue(key, out string? had) && long.TryParse(had, NumberStyles.Integer, CultureInfo.InvariantCulture, out long parsed) ? parsed : 0;
            values[key] = (count + 1).ToString(CultureInfo.InvariantCulture);
            WriteLocked();
        }
    }

    /// <summary>Takes a key out of the report.</summary>
    public static void Remove(string key)
    {
        if (path is null)
            return;

        lock (Gate)
        {
            if ((values.Remove(CleanKey(key)) || pendingWrite))
                WriteLocked();
        }
    }

    /// <summary>What the report says for a key, null when nothing or when there's no report.</summary>
    public static string? Get(string key)
    {
        lock (Gate)
            return values.TryGetValue(CleanKey(key), out string? value) ? value : null;
    }

    /// <summary>The report's text from its values, a line per key in the order given.</summary>
    internal static string Format(IEnumerable<KeyValuePair<string, string>> entries)
    {
        var text = new StringBuilder();
        foreach ((string key, string value) in entries)
            text.Append(key).Append('=').Append(value).Append('\n');
        return text.ToString();
    }

    /// <summary>Points the report at another file (null for none) with no values, for a test; the previous state comes back on dispose.</summary>
    internal static IDisposable UseForTesting(string? file)
    {
        lock (Gate)
        {
            var scope = new TestingScope(path, new Dictionary<string, string>(values, StringComparer.Ordinal), writes, pendingWrite);
            path = file;
            values.Clear();
            writes = 0;
            pendingWrite = false;
            return scope;
        }
    }

    private static string? Read()
    {
        string? file = Environment.GetEnvironmentVariable(Variable);
        return string.IsNullOrWhiteSpace(file) ? null : Path.GetFullPath(file.Trim());
    }

    private static string CleanKey(string key) =>
        (key ?? string.Empty).Trim().Replace('=', '_').Replace('\r', '_').Replace('\n', '_');

    private static string CleanValue(string value) =>
        (value ?? string.Empty).Replace("\r\n", " ").Replace('\r', ' ').Replace('\n', ' ');

    // Written whole to a file beside it and moved over it, so a reader never sees half of one
    private static void WriteLocked()
    {
        if (path is null)
            return;

        string target = path;
        try
        {
            if (Path.GetDirectoryName(target) is { Length: > 0 } folder)
                Directory.CreateDirectory(folder);

            string temporary = target + ".tmp";
            File.WriteAllText(temporary, Format(values), new UTF8Encoding(false));
            pendingWrite = !ReplaceReport(temporary, target);
            if (!pendingWrite)
                writes++;
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or ArgumentException or NotSupportedException)
        {
            // A report that can't be written is off for the session, it's never worth more than the program
            path = null;
            Log.Warning($"[Windows] The platform report couldn't be written to {target} and is off, {e.Message}");
        }
    }

    private static bool ReplaceReport(string temporary, string target)
    {
        for (int attempt = 0; ; attempt++)
        {
            try
            {
                File.Move(temporary, target, overwrite: true);
                return true;
            }
            catch (Exception e) when (e.HResult is unchecked((int)0x80070005) // ERROR_ACCESS_DENIED
                or unchecked((int)0x80070020) // ERROR_SHARING_VIOLATION
                or unchecked((int)0x80070021)) // ERROR_LOCK_VIOLATION
            {
                // A reader may hold the old name briefly. Keep the report enabled even if it outlasts these retries.
                if (attempt == 3)
                    return false;
                Thread.Sleep(1 << attempt);
            }
        }
    }

    private sealed class TestingScope(string? previousPath, Dictionary<string, string> previousValues,
        int previousWrites, bool previousPendingWrite) : IDisposable
    {
        private bool done;

        public void Dispose()
        {
            lock (Gate)
            {
                if (done)
                    return;

                done = true;
                path = previousPath;
                values.Clear();
                foreach ((string key, string value) in previousValues)
                    values[key] = value;
                writes = previousWrites;
                pendingWrite = previousPendingWrite;
            }
        }
    }
}
