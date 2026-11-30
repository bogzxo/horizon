using Horizon.Platform;

namespace Horizon.Platform.Desktop;

/// <summary>Remembers the exact text selection sent to a macOS service until its reply arrives.</summary>
internal sealed class MacSelectionService
{
    internal const string PlainText = "public.utf8-plain-text";
    internal const string LegacyPlainText = "NSStringPboardType";

    private (string Pasteboard, TextInputContext Context)? sent;

    private static bool IsPlainText(string? type) => type is PlainText or LegacyPlainText;

    private static bool HasSelection(TextInputContext? context) =>
        context?.State.CommittedSelection is { IsFound: true, Length: > 0 };

    internal static bool CanRequest(TextInputContext? context, string? sendType, string? returnType) =>
        HasSelection(context) && IsPlainText(sendType) &&
        (string.IsNullOrEmpty(returnType) || IsPlainText(returnType));

    internal bool Write(TextInputContext? context, string pasteboard, Func<string, bool> writeText)
    {
        sent = null;
        if (context is null || !HasSelection(context) || !writeText(context.SelectedText))
            return false;

        sent = (pasteboard, context);
        return true;
    }

    internal bool IsAwaiting(string pasteboard) => sent?.Pasteboard == pasteboard;

    internal bool Read(string pasteboard, Func<string?> readText)
    {
        if (sent is not { } request || request.Pasteboard != pasteboard)
            return false;

        sent = null;
        if (readText() is not { } replacement)
            return false;

        request.Context.ReplaceSelection(replacement);
        return true;
    }
}
