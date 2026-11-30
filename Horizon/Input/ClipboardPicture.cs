namespace Horizon.Input;

/// <summary>
/// The picture and file list on the system's clipboard, for a box that takes pictures as well as text (a message to an
/// agent with a screenshot pasted in) or an explorer that pastes copied files. The platform says how they are read and
/// written, nothing on a platform that can't, and asking is never an error.
/// </summary>
public static class ClipboardPicture
{
    /// <summary>How the platform reads an image from the clipboard, as the bytes of a PNG, null for none. Set once by the platform.</summary>
    public static Func<byte[]?>? Reader { get; set; }

    /// <summary>How the platform puts a PNG image onto the clipboard. Set once by the platform.</summary>
    public static Action<ReadOnlyMemory<byte>>? Writer { get; set; }

    /// <summary>How the platform reads file paths currently on the clipboard. Set once by the platform.</summary>
    public static Func<IReadOnlyList<string>>? Files { get; set; }

    /// <summary>The picture on the clipboard as a PNG, null when there's none or it couldn't be read. On the thread asking.</summary>
    public static byte[]? Png()
    {
        try
        {
            return Reader?.Invoke();
        }
        catch (Exception)
        {
            return null;
        }
    }

    /// <summary>Writes PNG bytes to the clipboard when a platform writer is registered. Returns false if unavailable or on error.</summary>
    public static bool WritePng(ReadOnlyMemory<byte> png)
    {
        Action<ReadOnlyMemory<byte>>? writer = Writer;
        if (writer is null || png.IsEmpty)
            return false;

        try
        {
            writer(png);
            return true;
        }
        catch (Exception)
        {
            return false;
        }
    }

    /// <summary>Returns file paths currently on the clipboard, or an empty list when unavailable or on error.</summary>
    public static IReadOnlyList<string> ReadFiles()
    {
        try
        {
            return Files?.Invoke() ?? [];
        }
        catch (Exception)
        {
            return [];
        }
    }
}
