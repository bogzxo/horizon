using System.Numerics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using static Horizon.Platform.Desktop.MacObjC;

namespace Horizon.Platform.Desktop;

/// <summary>Gives SDL's Cocoa field editor the focused Horizon control's text and geometry.</summary>
[SupportedOSPlatform("macos")]
internal static unsafe class MacTextInputClient
{
    private const string ObjC = "/usr/lib/libobjc.A.dylib";
    private static nint window;
    private static nint responderClass;
    private static TextInputContext? published;
    private static (TextInputState State, TextInputEdit Edit)? pending;
    private static nint selectedRange, markedRange, hasMarkedText, substring, firstRect, indexForPoint, setMark, unmark, insert;

    internal static void Attach(nint cocoaWindow) => window = cocoaWindow;

    internal static void Detach()
    {
        window = 0;
        published = null;
        pending = null;
        // SDL owns the class and may create more responders later. Originals remain available for every instance.
    }

    internal static void InstallResponder()
    {
        if (window == 0 || responderClass != 0)
            return;
        nint type = Class("SDLTranslatorResponder");
        if (type == 0)
            return;

        responderClass = type;
        selectedRange = Replace("selectedRange", (nint)(delegate* unmanaged[Cdecl]<nint, nint, NSRange>)&Selected);
        markedRange = Replace("markedRange", (nint)(delegate* unmanaged[Cdecl]<nint, nint, NSRange>)&Marked);
        hasMarkedText = Replace("hasMarkedText", (nint)(delegate* unmanaged[Cdecl]<nint, nint, byte>)&HasMark);
        substring = Replace("attributedSubstringForProposedRange:actualRange:",
            (nint)(delegate* unmanaged[Cdecl]<nint, nint, NSRange, NSRange*, nint>)&Substring);
        firstRect = Replace("firstRectForCharacterRange:actualRange:",
            (nint)(delegate* unmanaged[Cdecl]<nint, nint, NSRange, NSRange*, MacRect>)&FirstRect);
        indexForPoint = Replace("characterIndexForPoint:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, MacPoint, nuint>)&IndexForPoint);

        // Install mutations together. An SDL update that removes a selector keeps SDL's complete editing path.
        if (Method("setMarkedText:selectedRange:replacementRange:") == 0 ||
            Method("unmarkText") == 0 || Method("insertText:replacementRange:") == 0)
            return;

        setMark = Replace("setMarkedText:selectedRange:replacementRange:",
            (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, NSRange, NSRange, void>)&SetMark);
        unmark = Replace("unmarkText", (nint)(delegate* unmanaged[Cdecl]<nint, nint, void>)&Unmark);
        insert = Replace("insertText:replacementRange:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, NSRange, void>)&Insert);
    }

    private static nint Method(string name) => class_getInstanceMethod(responderClass, Sel(name));

    private static nint Replace(string name, nint implementation)
    {
        nint method = Method(name);
        if (method == 0)
            return 0;

        nint original = method_getImplementation(method);
        class_replaceMethod(responderClass, Sel(name), implementation, method_getTypeEncoding(method));
        return original;
    }

    internal static void Publish(TextInputContext? context)
    {
        InstallResponder();
        TextInputContext? previous = published;
        published = context;
        bool differentOwner = !ReferenceEquals(previous?.Owner, context?.Owner);
        if (differentOwner || ReferenceEquals(pending?.Edit, context?.LastEdit))
            pending = null;

        nint responder = Responder();
        if (responder == 0)
            return;
        nint input = Send(responder, Sel("inputContext"));
        if (input == 0)
            return;

        if (differentOwner && previous is not null)
        {
            published = null;
            SendVoid(input, Sel("discardMarkedText"));
            published = context;
        }
        if (context is not null)
            SendVoid(input, Sel("invalidateCharacterCoordinates"));
    }

    private static nint Responder()
    {
        if (window == 0 || responderClass == 0)
            return 0;

        nint responder = Send(window, Sel("firstResponder"));
        if (responder != 0 && ClassOf(responder) == responderClass)
            return responder;

        // SDL keeps its zero-sized translator as a direct subview while the content view exists.
        nint subviews = Send(Send(window, Sel("contentView")), Sel("subviews"));
        nuint count = SendUInt(subviews, Sel("count"));
        for (nuint i = 0; i < count; i++)
        {
            nint child = Send(subviews, Sel("objectAtIndex:"), (nint)i);
            if (ClassOf(child) == responderClass)
                return child;
        }
        return 0;
    }

    private static TextInputContext? Context(nint responder) =>
        window != 0 && Send(responder, Sel("window")) == window ? published : null;

    internal static TextInputContext? FocusedContext(nint cocoaWindow) =>
        window != 0 && cocoaWindow == window ? published : null;

    private static TextInputState Current(TextInputContext context) => pending?.State ?? context.State;

    // SDL posts physical keys before it asks Cocoa's input manager to interpret them. Check at that point, so the
    // Return or Escape that ends a preedit cannot leak into the editor after the callback has already cleared it.
    internal static bool Composing => published is { } context && Current(context).Mark.HasValue && Responder() != 0;

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static NSRange Selected(nint self, nint selector)
    {
        try { if (Context(self) is { } context) return Native(Current(context).Selection); }
        catch (Exception) { }
        return ((delegate* unmanaged[Cdecl]<nint, nint, NSRange>)selectedRange)(self, selector);
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static NSRange Marked(nint self, nint selector)
    {
        try { if (Context(self) is { } context) return Native(Current(context).MarkedRange); }
        catch (Exception) { }
        return ((delegate* unmanaged[Cdecl]<nint, nint, NSRange>)markedRange)(self, selector);
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static byte HasMark(nint self, nint selector)
    {
        try { if (Context(self) is { } context) return Current(context).Mark.HasValue ? (byte)1 : (byte)0; }
        catch (Exception) { }
        return ((delegate* unmanaged[Cdecl]<nint, nint, byte>)hasMarkedText)(self, selector);
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static nint Substring(nint self, nint selector, NSRange requested, NSRange* actual)
    {
        try
        {
            if (Context(self) is { } context)
            {
                string? text = Current(context).Substring(Managed(requested), out var covered);
                if (actual != null)
                    *actual = Native(covered);
                return text is null ? 0 : Attributed(text);
            }
        }
        catch (Exception) { }
        return ((delegate* unmanaged[Cdecl]<nint, nint, NSRange, NSRange*, nint>)substring)(self, selector, requested, actual);
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static MacRect FirstRect(nint self, nint selector, NSRange requested, NSRange* actual)
    {
        try
        {
            if (Context(self) is { } context)
            {
                var rect = context.FirstRect(Current(context), Managed(requested), out var covered);
                if (actual != null)
                    *actual = Native(covered);
                return rect is { } geometry ? SendRect(window, Sel("convertRectToScreen:"), InWindow(geometry)) : default;
            }
        }
        catch (Exception) { }
        return ((delegate* unmanaged[Cdecl]<nint, nint, NSRange, NSRange*, MacRect>)firstRect)(self, selector, requested, actual);
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static nuint IndexForPoint(nint self, nint selector, MacPoint point)
    {
        try
        {
            if (Context(self) is { } context)
            {
                var rect = SendRect(window, Sel("convertRectFromScreen:"), new MacRect(point.X, point.Y, 0, 0));
                var frame = ContentInWindow();
                var local = new Vector2((float)(rect.X - frame.X), (float)(frame.Y + frame.Height - rect.Y));
                int index = context.CharacterIndex(Current(context), local);
                return index >= 0 ? (nuint)index : NSRange.NotFoundLocation;
            }
        }
        catch (Exception) { }
        return ((delegate* unmanaged[Cdecl]<nint, nint, MacPoint, nuint>)indexForPoint)(self, selector, point);
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void SetMark(nint self, nint selector, nint value, NSRange selected, NSRange replacement)
    {
        try
        {
            if (Context(self) is { } context)
            {
                TextInputState current = Current(context);
                TextInputState next = current.WithMark(ReadText(value), Managed(selected), Managed(replacement));
                Edit(context, next, new TextInputEdit(current, TextInputRange.None, string.Empty, next.Mark));
                return;
            }
        }
        catch (Exception) { }
        ((delegate* unmanaged[Cdecl]<nint, nint, nint, NSRange, NSRange, void>)setMark)(self, selector, value, selected, replacement);
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Unmark(nint self, nint selector)
    {
        try
        {
            if (Context(self) is { } context)
            {
                if (Current(context).Mark is { } mark)
                    Commit(context, mark.Text, TextInputRange.None);
                return;
            }
        }
        catch (Exception) { }
        ((delegate* unmanaged[Cdecl]<nint, nint, void>)unmark)(self, selector);
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Insert(nint self, nint selector, nint value, NSRange replacement)
    {
        try
        {
            // Ordinary typing still goes through SDL so pairing, completion, multi-caret typing and terminals keep
            // their keyboard behavior. Only replacements and marked commits need the text context's range edit.
            if (Context(self) is { } context && (!replacement.IsNotFound || Current(context).Mark is not null))
            {
                TextInputRange range = Managed(replacement);
                if (range.IsFound || replacement.IsNotFound)
                    Commit(context, ReadText(value), range);
                return;
            }
        }
        catch (Exception) { }
        ((delegate* unmanaged[Cdecl]<nint, nint, nint, NSRange, void>)insert)(self, selector, value, replacement);
    }

    private static void Commit(TextInputContext context, string text, TextInputRange replacement)
    {
        TextInputState current = Current(context);
        if (!current.TryCommit(text, replacement, out var target, out string inserted))
            return;

        int start = target.Start - current.Start;
        inserted = inserted.ReplaceLineEndings("\n");
        string next = string.Concat(current.Committed.AsSpan(0, start), inserted,
            current.Committed.AsSpan(target.End - current.Start));
        Edit(context, new TextInputState(current.Start, next, new TextInputRange(target.Start + inserted.Length, 0)),
            new TextInputEdit(current, target, inserted));
    }

    private static void Edit(TextInputContext context, TextInputState next, TextInputEdit request)
    {
        context.Edit(request);
        pending = (next, request);
    }

    private static nint Attributed(string text)
    {
        nint value;
        fixed (char* utf16 = text)
            value = StringWithCharacters(Class("NSString"), Sel("stringWithCharacters:length:"), utf16, (nuint)text.Length);
        nint made = Send(Send(Class("NSAttributedString"), Sel("alloc")), Sel("initWithString:"), value);
        return Send(made, Sel("autorelease"));
    }

    private static string ReadText(nint value)
    {
        if (value == 0)
            return string.Empty;
        if (SendBool(value, Sel("isKindOfClass:"), Class("NSAttributedString")))
            value = Send(value, Sel("string"));
        int length = (int)SendUInt(value, Sel("length"));
        return string.Create(length, value, static (chars, str) =>
        {
            fixed (char* utf16 = chars)
                GetCharacters(str, Sel("getCharacters:range:"), utf16, new NSRange(0, (nuint)chars.Length));
        });
    }

    private static NSRange Native(TextInputRange value) =>
        value.IsFound ? new NSRange((nuint)value.Start, (nuint)value.Length) : NSRange.NotFound;

    private static TextInputRange Managed(NSRange value) => value.IsNotFound || value.Location > int.MaxValue
        ? TextInputRange.None : new TextInputRange((int)value.Location, (int)Math.Min(value.Length, int.MaxValue));

    private static MacRect ContentInWindow()
    {
        nint view = Send(window, Sel("contentView"));
        return ConvertViewRect(view, Sel("convertRect:toView:"), SendRect(view, Sel("bounds")), 0);
    }

    private static MacRect InWindow(TextInputRect rect)
    {
        var frame = ContentInWindow();
        return new MacRect(frame.X + rect.X, frame.Y + frame.Height - rect.Y - rect.Height, rect.Width, rect.Height);
    }

    internal static void ShowDefinition(string word, Vector2 point)
    {
        if (window == 0)
            return;
        nint view = Send(window, Sel("contentView"));
        nint selector = Sel("showDefinitionForAttributedString:atPoint:");
        if (!RespondsTo(view, selector))
            return;

        var origin = InWindow(new TextInputRect(point.X, point.Y, 0, 0));
        MacPoint local = ConvertPoint(view, Sel("convertPoint:fromView:"), new MacPoint(origin.X, origin.Y), 0);
        ShowDefinitionNative(view, selector, Attributed(word), local);
    }

    internal static bool Exercise(string operation, string text, int start, int length)
    {
        nint responder = Responder();
        if (responder == 0 || published is null ||
            setMark == 0 || insert == 0 || substring == 0 || firstRect == 0 || indexForPoint == 0)
            return false;

        switch (operation)
        {
            case "mark":
                SendMark(responder, Sel("setMarkedText:selectedRange:replacementRange:"), NSString(text),
                    new NSRange((nuint)start, (nuint)length), NSRange.NotFound);
                var marked = SendRange(responder, Sel("markedRange"));
                var selected = SendRange(responder, Sel("selectedRange"));
                return SendBool(responder, Sel("hasMarkedText")) && marked.Length == (nuint)text.Length &&
                    selected.Location == marked.Location + (nuint)start && selected.Length == (nuint)length;

            case "insert":
                SendInsert(responder, Sel("insertText:replacementRange:"), NSString(text),
                    start < 0 ? NSRange.NotFound : new NSRange((nuint)start, (nuint)length));
                return !SendBool(responder, Sel("hasMarkedText"));

            case "substring":
                var proposed = new NSRange((nuint)start, (nuint)length);
                NSRange actual;
                nint result = SendSubstring(responder, Sel("attributedSubstringForProposedRange:actualRange:"), proposed, &actual);
                return ReadText(result) == text && actual.Location == proposed.Location && actual.Length == proposed.Length;

            case "geometry":
                return CheckGeometry(responder, new NSRange((nuint)start, (nuint)length));

            default:
                return false;
        }
    }

    private static bool CheckGeometry(nint responder, NSRange requested)
    {
        nint rectSelector = Sel("firstRectForCharacterRange:actualRange:");
        NSRange actual;
        MacRect screen = SendRect(responder, rectSelector, requested, &actual);
        if (screen.Width <= 0 || screen.Height <= 0 || actual.Location != requested.Location || actual.Length != requested.Length)
            return false;

        var point = new MacPoint(screen.X + screen.Width * 0.25, screen.Y + screen.Height * 0.5);
        nuint index = SendIndex(responder, Sel("characterIndexForPoint:"), point);
        if (index != requested.Location)
            return false;

        NSRange returned;
        MacRect roundTrip = SendRect(responder, rectSelector, new NSRange(index, requested.Length), &returned);
        return returned.Location == actual.Location && returned.Length == actual.Length
            && Near(roundTrip.X, screen.X) && Near(roundTrip.Y, screen.Y)
            && Near(roundTrip.Width, screen.Width) && Near(roundTrip.Height, screen.Height);

        static bool Near(double value, double expected) => Math.Abs(value - expected) <= 0.25;
    }

    internal static string Describe()
    {
        nint responder = Responder();
        if (responder == 0 || published is not { } context || selectedRange == 0 || firstRect == 0)
            return "No focused Cocoa text client.";

        NSRange selected = SendRange(responder, Sel("selectedRange"));
        NSRange actual;
        MacRect result = SendRect(responder, Sel("firstRectForCharacterRange:actualRange:"),
            new NSRange(selected.Location, 0), &actual);
        MacRect local = SendRect(window, Sel("convertRectFromScreen:"), result);
        MacRect frame = ContentInWindow();
        var caret = context.Caret;
        return FormattableString.Invariant(
            $"selectedRange=({selected.Location},{selected.Length}) firstRectForCharacterRange:actualRange:=({result.X:0.##},{result.Y:0.##},{result.Width:0.##},{result.Height:0.##}) screen points actualRange=({actual.Location},{actual.Length}) client=({local.X - frame.X:0.##},{frame.Y + frame.Height - local.Y - local.Height:0.##}) UI caret=({caret.X:0.##},{caret.Y:0.##})");
    }

    [DllImport(ObjC)] private static extern nint class_getInstanceMethod(nint type, nint name);
    [DllImport(ObjC)] private static extern nint method_getImplementation(nint method);
    [DllImport(ObjC)] private static extern nint method_getTypeEncoding(nint method);
    [DllImport(ObjC)] private static extern nint class_replaceMethod(nint type, nint name, nint implementation, nint encoding);
    [DllImport(ObjC, EntryPoint = "objc_msgSend")]
    private static extern nint StringWithCharacters(nint self, nint selector, char* text, nuint length);
    [DllImport(ObjC, EntryPoint = "objc_msgSend")]
    private static extern void GetCharacters(nint self, nint selector, char* text, NSRange range);
    [DllImport(ObjC, EntryPoint = "objc_msgSend")]
    private static extern NSRange SendRange(nint self, nint selector);
    [DllImport(ObjC, EntryPoint = "objc_msgSend")]
    private static extern void SendMark(nint self, nint selector, nint text, NSRange selected, NSRange replacement);
    [DllImport(ObjC, EntryPoint = "objc_msgSend")]
    private static extern void SendInsert(nint self, nint selector, nint text, NSRange replacement);
    [DllImport(ObjC, EntryPoint = "objc_msgSend")]
    private static extern nint SendSubstring(nint self, nint selector, NSRange proposed, NSRange* actual);
    [DllImport(ObjC, EntryPoint = "objc_msgSend")]
    private static extern nuint SendIndex(nint self, nint selector, MacPoint point);
    [DllImport(ObjC, EntryPoint = "objc_msgSend")]
    private static extern MacPoint ConvertPoint(nint self, nint selector, MacPoint point, nint view);
    [DllImport(ObjC, EntryPoint = "objc_msgSend")]
    private static extern void ShowDefinitionNative(nint self, nint selector, nint text, MacPoint point);

    // The NSView rectangle conversion has a third argument; macOS Intel returns CGRect via objc_msgSend_stret.
    private static MacRect ConvertViewRect(nint view, nint selector, MacRect bounds, nint otherView)
    {
        if (RuntimeInformation.ProcessArchitecture == Architecture.Arm64)
            return ConvertRect(view, selector, bounds, otherView);
        MacRect result;
        ConvertRectStret(&result, view, selector, bounds, otherView);
        return result;
    }

    [DllImport(ObjC, EntryPoint = "objc_msgSend")]
    private static extern MacRect ConvertRect(nint self, nint selector, MacRect rect, nint view);
    [DllImport(ObjC, EntryPoint = "objc_msgSend_stret")]
    private static extern void ConvertRectStret(MacRect* result, nint self, nint selector, MacRect rect, nint view);
}
