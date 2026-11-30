using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Input;
using Horizon.Logging;

namespace Horizon.Platform.Desktop;

/// <summary>Draws IMM32 preedit in the focused control and keeps the native candidate list beside it.</summary>
[SupportedOSPlatform("windows")]
internal sealed unsafe partial class Win32Ime(nint hwnd)
{
    internal const uint GcsCompAttr = 0x0010;
    private const uint WmImeRequest = 0x0288;
    private const uint ImrQueryCharPosition = 0x0006;
    private const uint ImnCloseCandidate = 0x0004, ImnOpenCandidate = 0x0005;
    private const uint CfsForcePosition = 0x0020;
    private const uint UnicodeNoChar = 0xFFFF;
    private const int ImmErrorNoData = -1;
    private const byte AttrTargetConverted = 1, AttrTargetNotConverted = 3;
    private const uint GcsCompClause = 0x0020, GcsDeltaStart = 0x0100;
    private const uint PreeditChanges = Win32.GCS_COMPSTR | GcsCompAttr | Win32.GCS_CURSORPOS | GcsCompClause | GcsDeltaStart;
    private const uint CompositionData = 0x1FBF; // All GCS flags, excluding CS_INSERTCHAR and CS_NOMOVECARET.
    private static readonly nint HideCompositionWindow = unchecked((nint)0x80000000u);

    private Win32.RECT? caret;
    private uint candidateLists;
    private bool composing, positioningFailed, compositionFailed;

    internal bool HandleMessage(nint window, uint message, nint wParam, nint lParam, out nint result)
    {
        result = 0;
        if (compositionFailed && message != Win32.WM_UNICHAR)
            return false;

        switch (message)
        {
            case Win32.WM_UNICHAR:
                if (wParam == UnicodeNoChar)
                {
                    result = 1;
                    return true;
                }

                // Invalid scalars must never become isolated UTF-16 surrogate events.
                return (nuint)wParam > 0x10FFFF ||
                    GlfwKeyboard.ScalarText((uint)wParam) is not { } text ||
                    Win32Services.RaiseInput(InputEvent.Typed(text));
            case Win32.WM_IME_SETCONTEXT:
                result = Win32.DefSubclassProc(window, message, wParam, lParam & ~HideCompositionWindow);
                return true;
            case Win32.WM_IME_STARTCOMPOSITION:
                if (caret is { } start)
                    Position(start);
                return Dispatch(message, 0, null, null, 0, []);
            case Win32.WM_IME_COMPOSITION:
                return ReadComposition((uint)lParam);
            case Win32.WM_IME_ENDCOMPOSITION:
                candidateLists = 0;
                return Dispatch(message, 0, null, null, 0, []);
            case Win32.WM_KILLFOCUS:
                if (composing)
                    Dispatch(Win32.WM_IME_ENDCOMPOSITION, 0, null, null, 0, []);
                break;
            case Win32.WM_IME_NOTIFY when wParam == ImnOpenCandidate:
                candidateLists |= (uint)lParam;
                if (caret is { } candidate)
                    Position(candidate);
                break;
            case Win32.WM_IME_NOTIFY when wParam == ImnCloseCandidate:
                candidateLists &= ~(uint)lParam;
                break;
            case WmImeRequest when wParam == ImrQueryCharPosition:
                if (lParam != 0 && AnswerPosition((ImeCharPosition*)lParam))
                {
                    result = 1;
                    return true;
                }
                break;
        }
        return false;
    }

    private bool ReadComposition(uint flags)
    {
        if ((flags & (PreeditChanges | Win32.GCS_RESULTSTR)) == 0)
            return Dispatch(Win32.WM_IME_COMPOSITION, flags, null, null, 0, []);

        nint context = Win32.ImmGetContext(hwnd);
        if (context == 0)
            return false;

        try
        {
            string? commit = (flags & Win32.GCS_RESULTSTR) != 0 ? ReadText(context, Win32.GCS_RESULTSTR) : null;
            string? preedit = (flags & PreeditChanges) != 0 ? ReadText(context, Win32.GCS_COMPSTR) : null;
            int cursor = preedit is null ? 0 : Win32.ImmGetCompositionStringW(context, Win32.GCS_CURSORPOS, null, 0);
            byte[] attributes = preedit is null ? [] : ReadBytes(context, GcsCompAttr) ?? [];
            return Dispatch(Win32.WM_IME_COMPOSITION, flags, preedit, commit, cursor, attributes);
        }
        catch (InvalidOperationException error)
        {
            compositionFailed = true;
            if (composing)
                Dispatch(Win32.WM_IME_ENDCOMPOSITION, 0, null, null, 0, []);
            Win32Report.Set("ime.installed", false);
            Log.Warning($"[Windows] Native IME composition is off for this session. {error.Message}");
            return false;
        }
        finally
        {
            if (!Win32.ImmReleaseContext(hwnd, context))
                PositionFailed("ImmReleaseContext");
        }
    }

    private static string? ReadText(nint context, uint index) =>
        ReadBytes(context, index) is { } bytes && bytes.Length % sizeof(char) == 0
            ? new string(MemoryMarshal.Cast<byte, char>(bytes))
            : null;

    private static byte[]? ReadBytes(nint context, uint index)
    {
        int count = Win32.ImmGetCompositionStringW(context, index, null, 0);
        if (count == ImmErrorNoData)
            return null;
        if (count < 0)
            throw new InvalidOperationException($"ImmGetCompositionStringW({index:X}) returned {count}.");
        if (count == 0)
            return [];

        byte[] bytes = new byte[count];
        fixed (byte* pointer = bytes)
        {
            int copied = Win32.ImmGetCompositionStringW(context, index, pointer, (uint)count);
            if (copied == ImmErrorNoData)
                return null;
            if (copied < 0 || copied > count)
                throw new InvalidOperationException($"ImmGetCompositionStringW({index:X}) returned {copied} for {count} bytes.");
            return copied == count ? bytes : bytes[..copied];
        }
    }

    // The window thread raises the decoded events through the same input queue as the physical keyboard.
    // The self-test supplies what IMM would have read, without changing the system's input method.
    internal bool Dispatch(uint message, uint flags, string? preedit, string? commit, int cursor, byte[] attributes)
    {
        bool handled = Decode(message, flags, preedit, commit, cursor, attributes, out var typed, out var composition);
        if (typed is { } text && !Win32Services.RaiseInput(text))
            return false;
        if (composition is { } update)
        {
            composing = update.Text?.Length > 0;
            Win32Services.RaiseInput(update);
        }
        return handled;
    }

    // True consumes the original message. In particular, the default IME window must not translate a
    // GCS_RESULTSTR we've delivered into WM_IME_CHAR and then into WM_CHAR.
    internal static bool Decode(uint message, uint flags, string? preedit, string? commit, int cursor,
        ReadOnlySpan<byte> attributes, out InputEvent? typed, out InputEvent? composition)
    {
        typed = composition = null;
        switch (message)
        {
            case Win32.WM_IME_STARTCOMPOSITION:
                return true;
            case Win32.WM_IME_ENDCOMPOSITION:
                composition = InputEvent.Composition(string.Empty, 0, 0);
                return true;
            case Win32.WM_IME_COMPOSITION:
                if ((flags & Win32.GCS_RESULTSTR) != 0)
                {
                    // When the result could not be read, leave the legacy default path to deliver it.
                    if (commit is null)
                        return false;
                    if (commit.Length > 0)
                        typed = InputEvent.Typed(commit);
                }
                if ((flags & PreeditChanges) != 0 && preedit is not null)
                {
                    var (start, length) = Selection(preedit.Length, cursor, attributes);
                    composition = InputEvent.Composition(preedit, start, length);
                }
                else if ((flags & CompositionData) == 0 || commit is not null)
                {
                    composition = InputEvent.Composition(string.Empty, 0, 0);
                }
                return true;
            default:
                return false;
        }
    }

    private static (int Start, int Length) Selection(int textLength, int cursor, ReadOnlySpan<byte> attributes)
    {
        int limit = Math.Min(textLength, attributes.Length);
        int start = 0;
        while (start < limit && !IsTarget(attributes[start]))
            start++;
        if (start == limit)
            return (Math.Clamp(cursor, 0, textLength), 0);

        int end = start + 1;
        while (end < limit && IsTarget(attributes[end]))
            end++;
        return (start, end - start);
    }

    private static bool IsTarget(byte attribute) =>
        (attribute & 0x0F) is AttrTargetConverted or AttrTargetNotConverted;

    internal void SetCaret(int x, int y, int width, int height)
    {
        Win32.RECT client;
        if (!Win32.GetClientRect(hwnd, &client))
        {
            PositionFailed("GetClientRect");
            return;
        }
        if (client.Width <= 0 || client.Height <= 0)
            return;

        Win32.RECT rect = CandidateRect(client, x, y, width, height);
        caret = rect;
        if (Win32Report.Enabled)
            Win32Report.Set("ime.candidate", FormattableString.Invariant($"{rect.Left},{rect.Top},{rect.Width},{rect.Height}"));
        Position(rect);
    }

    internal static Win32.RECT CandidateRect(Win32.RECT client, int x, int y, int width, int height)
    {
        int left = Math.Clamp(x, client.Left, client.Right - 1);
        int top = Math.Clamp(y, client.Top, client.Bottom - 1);
        return new Win32.RECT
        {
            Left = left,
            Top = top,
            Right = left + Math.Clamp(width, 1, client.Right - left),
            Bottom = top + Math.Clamp(height, 1, client.Bottom - top),
        };
    }

    private void Position(Win32.RECT rect)
    {
        if (positioningFailed)
            return;

        nint context = Win32.ImmGetContext(hwnd);
        if (context == 0)
            return;

        try
        {
            var point = new Win32.POINT { X = rect.Left, Y = rect.Top };
            var composition = new CompositionForm { Style = Win32.CFS_POINT | CfsForcePosition, Position = point };
            if (!ImmSetCompositionWindow(context, &composition))
            {
                PositionFailed("ImmSetCompositionWindow");
                return;
            }

            var form = new CandidateForm
            {
                Style = Win32.CFS_EXCLUDE,
                Position = new Win32.POINT { X = rect.Left, Y = rect.Bottom },
                Exclude = rect,
            };
            for (uint remaining = candidateLists == 0 ? 1u : candidateLists; remaining != 0; remaining &= remaining - 1)
            {
                form.Index = (uint)System.Numerics.BitOperations.TrailingZeroCount(remaining);
                if (!ImmSetCandidateWindow(context, &form))
                {
                    PositionFailed("ImmSetCandidateWindow");
                    break;
                }
            }
        }
        finally
        {
            if (!Win32.ImmReleaseContext(hwnd, context))
                PositionFailed("ImmReleaseContext");
        }
    }

    private bool AnswerPosition(ImeCharPosition* position)
    {
        if (position->Size < sizeof(ImeCharPosition) || caret is not { } rect)
            return false;

        Win32.RECT client;
        Win32.POINT origin = default;
        if (!Win32.GetClientRect(hwnd, &client) || !Win32.ClientToScreen(hwnd, &origin))
        {
            PositionFailed("GetClientRect or ClientToScreen");
            return false;
        }

        position->Screen = new Win32.POINT { X = origin.X + rect.Left, Y = origin.Y + rect.Top };
        position->LineHeight = (uint)rect.Height;
        position->Document = new Win32.RECT
        {
            Left = origin.X + client.Left,
            Top = origin.Y + client.Top,
            Right = origin.X + client.Right,
            Bottom = origin.Y + client.Bottom,
        };
        return true;
    }

    private void PositionFailed(string call)
    {
        if (positioningFailed)
            return;

        positioningFailed = true;
        Log.Warning($"[Windows] {call} failed. Native IME candidate positioning is off for this session.");
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct CompositionForm
    {
        public uint Style;
        public Win32.POINT Position;
        public Win32.RECT Area;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct CandidateForm
    {
        public uint Index, Style;
        public Win32.POINT Position;
        public Win32.RECT Exclude;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct ImeCharPosition
    {
        public uint Size, Character;
        public Win32.POINT Screen;
        public uint LineHeight;
        public Win32.RECT Document;
    }

    [LibraryImport("imm32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool ImmSetCompositionWindow(nint context, CompositionForm* form);

    [LibraryImport("imm32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool ImmSetCandidateWindow(nint context, CandidateForm* form);
}
