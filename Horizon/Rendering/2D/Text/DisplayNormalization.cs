using System.Runtime.InteropServices;
using System.Text;

namespace Horizon.Rendering.Text;

// Hex runs with invariant globalization, in which string.Normalize returns its input. Use the platform's
// Unicode normalizer there without changing globalization for the rest of the application.
internal static unsafe partial class DisplayNormalization
{
    private const string CoreFoundation = "/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation";
    private const string Glib = "libglib-2.0.so.0";
    private static readonly bool Invariant = "e\u0301".Normalize(NormalizationForm.FormC).Length != 1;
    private static readonly Lazy<bool> HasGlib = new(() => NativeLibrary.TryLoad(Glib, out _));

    internal static char SingleNfc(string cluster)
    {
        try
        {
            if (!Invariant)
            {
                string nfc = cluster.Normalize(NormalizationForm.FormC);
                return nfc.Length == 1 ? nfc[0] : '\0';
            }

            if (OperatingSystem.IsWindows())
            {
                Span<char> buffer = stackalloc char[64];
                fixed (char* source = cluster)
                fixed (char* dest = buffer)
                    return NormalizeString(1, source, cluster.Length, dest, buffer.Length) == 1 ? dest[0] : '\0';
            }
            if (OperatingSystem.IsMacOS())
                return MacNfc(cluster);
            if (OperatingSystem.IsLinux() && HasGlib.Value)
                return LinuxNfc(cluster);
        }
        catch (Exception error) when (error is ArgumentException or DllNotFoundException or EntryPointNotFoundException)
        {
            // A malformed cluster or absent system normalizer can still use the overlay path.
        }
        return '\0';
    }

    private static char MacNfc(string cluster)
    {
        nint text = CFStringCreateMutable(0, 0);
        if (text == 0)
            return '\0';
        try
        {
            fixed (char* source = cluster)
                CFStringAppendCharacters(text, source, cluster.Length);
            CFStringNormalize(text, 2); // kCFStringNormalizationFormC
            return CFStringGetLength(text) == 1 ? (char)CFStringGetCharacterAtIndex(text, 0) : '\0';
        }
        finally
        {
            CFRelease(text);
        }
    }

    private static char LinuxNfc(string cluster)
    {
        nint nfc = g_utf8_normalize(cluster, -1, 1); // G_NORMALIZE_DEFAULT_COMPOSE
        if (nfc == 0)
            return '\0';
        try
        {
            string? text = Marshal.PtrToStringUTF8(nfc);
            return text?.Length == 1 ? text[0] : '\0';
        }
        finally
        {
            g_free(nfc);
        }
    }

    [LibraryImport("Normaliz.dll")] private static partial int NormalizeString(int form, char* source, int length, char* dest, int capacity);
    [LibraryImport(CoreFoundation)] private static partial nint CFStringCreateMutable(nint allocator, nint capacity);
    [LibraryImport(CoreFoundation)] private static partial void CFStringAppendCharacters(nint text, char* source, nint length);
    [LibraryImport(CoreFoundation)] private static partial void CFStringNormalize(nint text, nint form);
    [LibraryImport(CoreFoundation)] private static partial nint CFStringGetLength(nint text);
    [LibraryImport(CoreFoundation)] private static partial ushort CFStringGetCharacterAtIndex(nint text, nint index);
    [LibraryImport(CoreFoundation)] private static partial void CFRelease(nint text);
    [LibraryImport(Glib, StringMarshalling = StringMarshalling.Utf8)] private static partial nint g_utf8_normalize(string text, nint length, int mode);
    [LibraryImport(Glib)] private static partial void g_free(nint data);
}
