using Horizon.Content;
using Horizon.Engine;
using Horizon.Rendering;
using Horizon.Platform;
using System.Numerics;
using System.Text;

using Horizon.HIDL.Runtime;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>
/// A single line of text that can be edited. While it has the focus (it was clicked, or
/// <see cref="UIComponent.Focus"/> was called) whatever is typed on the keyboard goes into it,
/// and an <see cref="OnScreenKeyboard"/> or any other code can type into it with <see cref="Insert(char)"/>
/// and <see cref="Backspace"/>, focused or not.
/// <para>
/// It has a caret that typing happens at and a selection that typing replaces, and the keys that go with them.
/// The arrows, home and end move the caret (a word at a time with control, selecting with shift), backspace and
/// delete take a character (a word with control, and go on doing it while they are held), control with A selects
/// everything, and control with C, X and V copy, cut and paste. Clicking puts the caret where the click was,
/// dragging selects.
/// </para>
/// </summary>
public class TextBox : UIComponent
{
    private string style = "textbox";
    private string focusedStyle = "textbox_focused";

    /// <summary>
    /// The name of the skin region the box is drawn with, the one named after it with "_focused" on the end
    /// being what it wears while it is typed in, if the skin has that.
    /// </summary>
    public string Style
    {
        get => style;
        set
        {
            string stem = StyleStem(value, "_focused");
            if (stem == style)
                return;

            style = stem;
            focusedStyle = style + "_focused";
        }
    }

    private const float DEFAULT_WIDTH = 320.0f;
    private const float BLINK_INTERVAL = 0.5f;

    // How wide the soft ring round a box with the keyboard is
    private const float FOCUS_RING = 3.0f;

    private IRuntimeValue? changedHandler;
    private IRuntimeValue? submittedHandler;
    private float blink;

    private string text = string.Empty;
    private string compositionText = string.Empty;
    private int compositionCursor, compositionLength;
    private TextInputRange? compositionReplacement;

    private (string Text, int Start, int End, string Marked, int Cursor, int Length, TextInputRange? Replacement,
        UISkin Skin, float Scale, float Left, float Bottom, float Top, TextInputTransform Transform, object? Edit) lastTextContext;

    /// <summary>Transient IME preedit text shown inline at the caret before commit; does not mutate <see cref="Text"/>.</summary>
    public string CompositionText => compositionText;

    /// <summary>Caret offset within <see cref="CompositionText"/>.</summary>
    public int CompositionCursor => compositionCursor;

    protected override int CompositionPaintStamp => compositionText.Length == 0 ? 0 : HashCode.Combine(compositionText, compositionCursor);

    // Where typing happens, and where the selection started. Everything between the two is selected. Both count
    // characters from the start of the text
    private int caret, anchor;

    // How far the text is scrolled to the left to keep the caret in view, and where it was last drawn
    private float scroll;
    private float textLeft, textScale;
    private UISkin? paintedSkin;

    /// <summary>
    /// What is in the box. Setting it puts the caret at the end, as whatever the caret was in the middle of is gone.
    /// </summary>
    public string Text
    {
        get => text;
        set
        {
            value ??= string.Empty;
            if (value == text)
                return;

            text = value;
            caret = anchor = text.Length;
        }
    }

    /// <summary>Where the caret is, in characters from the start of the text.</summary>
    public int Caret => caret;

    /// <summary>What is selected, empty if nothing is.</summary>
    public string Selection => text[SelectionStart..SelectionEnd];

    private int SelectionStart => Math.Min(caret, anchor);
    private int SelectionEnd => Math.Max(caret, anchor);
    private bool HasSelection => caret != anchor;

    /// <summary>Shown, dimmed, while there is no text.</summary>
    public string Placeholder { get; set; } = string.Empty;

    /// <summary>The scale of the text, or zero to use the skin's.</summary>
    public float TextScale { get; set; }

    /// <summary>How many characters fit. Typing past it does nothing.</summary>
    public int MaxLength { get; set; } = 64;

    /// <summary>The only characters that can be typed, or null to allow everything the font can draw.</summary>
    public string? AllowedCharacters { get; set; }

    /// <summary>
    /// Whether the text is only there to be read, selected and copied, nothing typed, pasted, cut or deleted. A value
    /// somebody wants out of a properties panel (a path, a size) without being able to change it by accident.
    /// </summary>
    public bool ReadOnly { get; set; }

    // A soft keyboard comes up for a box a finger focused, unless nothing can be typed into it
    protected internal override bool WantsTextInput => !ReadOnly;

    /// <summary>Called with the new text whenever typing changes it.</summary>
    public Action<string>? OnChanged { get; set; }

    /// <summary>Called with the text when enter is pressed, or <see cref="Submit"/> is called.</summary>
    public Action<string>? OnSubmitted { get; set; }

    /// <summary>
    /// Told the editing keys the box has no use for, up, down and the pages (<see cref="UIKeyboard"/>'s codes), for a
    /// box that stands in front of a list and moves it with them, a command palette.
    /// </summary>
    public Action<char>? OnKey { get; set; }

    /// <summary>
    /// Offered every key before the box does anything with it (<see cref="UIKeyboard"/>'s codes and what's typed), true
    /// when it was taken and the box leaves it be. For a box in front of a list that wants Enter, or a Backspace on
    /// nothing, as well as the arrows, a file dialog's name.
    /// </summary>
    public Func<char, bool>? TakeKey { get; set; }

    /* A button in the box, for whatever fills it in some other way than typing. A file dialog, a list to pick
       from, a clear. It is part of the box and not a component of its own, so a box with one is laid out like a
       box without */

    private IRuntimeValue? buttonHandler;

    /// <summary>
    /// What the button in the box says, "..." for one that opens something to pick from. Empty, which is what it
    /// is unless set, for a box without a button. In a layout that is <c>button: "..."</c>.
    /// </summary>
    public string ButtonLabel { get; set; } = string.Empty;

    /// <summary>Which end of the box the button is at, the left unless told the right (<c>button_side: "right"</c>).</summary>
    public bool ButtonOnRight { get; set; }

    /// <summary>How wide the button is, 0 for as wide as the box is tall.</summary>
    public float ButtonWidth { get; set; }

    /// <summary>Called when the button is pressed, <c>on_button</c> in a layout.</summary>
    public Action? OnButtonPressed { get; set; }

    /// <summary>Whether the box has a button.</summary>
    public bool HasButton => ButtonLabel.Length > 0;

    /// <summary>
    /// Whether it's only what is typed, no box, no rim and no ring round it, for a box that sits on a card which is its
    /// box already (a palette's, Spotlight's). A skin's art for a box is drawn whatever this says.
    /// </summary>
    public bool Bare { get; set; }

    /// <summary>
    /// Whether what's in it shows only while it's typed in. Something drawn over it says it the rest of the time, the
    /// <see cref="Breadcrumbs"/> of a file dialog's path.
    /// </summary>
    public bool TextWhileTyped { get; set; }

    /// <summary>A Codicon drawn at its left, before what is typed (search for a box that finds), empty for none.</summary>
    public string LeadIcon { get; set; } = string.Empty;

    /// <summary>
    /// Whether what's typed is a secret (a password), drawn as a star a letter and never copied out. What it says is still
    /// <see cref="Text"/> for whoever asked.
    /// </summary>
    public bool Secret { get; set; }

    // What's drawn of the text, itself or a star for each letter of a secret, kept while it's as long
    private string masked = string.Empty;

    private new string Shown
    {
        get
        {
            if (!Secret)
                return text;
            if (masked.Length != text.Length)
                masked = new string('*', text.Length);
            return masked;
        }
    }

    /// <summary>Where the button is, as the box was last laid out. Empty for a box without one.</summary>
    public UIRect ButtonBounds
    {
        get
        {
            if (!HasButton || Bounds.IsEmpty)
                return default;

            float width = MathF.Min(ButtonWidth > 0.0f ? ButtonWidth : Bounds.Height, Bounds.Width * 0.5f);
            return ButtonOnRight
                ? new UIRect(new Vector2(Bounds.Max.X - width, Bounds.Min.Y), Bounds.Max)
                : new UIRect(Bounds.Min, new Vector2(Bounds.Min.X + width, Bounds.Max.Y));
        }
    }

    /// <summary>Presses the button of the box, the way a click on it does.</summary>
    public void PressButton()
    {
        if (!HasButton)
            return;

        OnButtonPressed?.Invoke();
        InvokeScript(buttonHandler);
    }

    // Whether the press that is going on started on the button, which is then not a press on the text
    private bool pressedButton;

    public TextBox()
    {
        Padding = new UIEdges(12.0f, 8.0f);
    }

    public TextBox(string text)
        : this()
    {
        Text = text;
    }

    protected override bool HitTestVisible => true;

    protected internal override bool Focusable => true;

    protected internal override bool Navigable => true;

    // Confirming on a text box starts typing into it
    protected internal override void OnActivate() => Focus();

    /// <summary>
    /// Types a character where the caret is (the end of the text, unless it was moved), if it is allowed and there
    /// is room. Whatever is selected is typed over.
    /// </summary>
    public bool Insert(char character)
    {
        if (ReadOnly || char.IsControl(character) || char.GetUnicodeCategory(character) == System.Globalization.UnicodeCategory.PrivateUse)
            return false;
        if (AllowedCharacters is not null && !AllowedCharacters.Contains(character))
            return false;
        if (text.Length - (SelectionEnd - SelectionStart) >= MaxLength)
            return false;

        int at = SelectionStart;
        text = string.Concat(text.AsSpan(0, at), new ReadOnlySpan<char>(in character), text.AsSpan(SelectionEnd));
        caret = anchor = at + 1;

        Changed();
        return true;
    }

    /// <summary>Types as much of a string as is allowed and fits.</summary>
    public void Insert(string text)
    {
        foreach (char character in text)
            Insert(character);
    }

    protected internal override void OnPaste(string text)
    {
        // One line of it, a text box has no use for the rest
        int end = text.AsSpan().IndexOfAny('\r', '\n');
        Insert(end < 0 ? text : text[..end]);
    }

    /// <summary>Removes what is selected, or failing that the character before the caret (the last one, unless the caret was moved).</summary>
    public void Backspace()
    {
        if (!HasSelection)
            anchor = Math.Max(0, caret - 1);

        RemoveSelection();
    }

    /// <summary>Removes what is selected, or failing that the character after the caret.</summary>
    public void Delete()
    {
        if (!HasSelection)
            anchor = Math.Min(text.Length, caret + 1);

        RemoveSelection();
    }

    /// <summary>Removes all of the text.</summary>
    public void Clear()
    {
        SelectAll();
        RemoveSelection();
    }

    /// <summary>Selects everything, with the caret at the end.</summary>
    public void SelectAll()
    {
        anchor = 0;
        caret = text.Length;
        blink = 0.0f;
    }

    /// <summary>Selects from one character to another, the caret at the second, a file's name without its extension.</summary>
    public void Select(int from, int to)
    {
        anchor = Math.Clamp(from, 0, text.Length);
        caret = Math.Clamp(to, 0, text.Length);
        blink = 0.0f;
    }

    /// <summary>Helper to take what is selected out of the text, which is a change only if anything was.</summary>
    private void RemoveSelection()
    {
        if (!HasSelection || ReadOnly)
            return;

        int at = SelectionStart;
        text = text.Remove(at, SelectionEnd - at);
        caret = anchor = at;

        Changed();
    }

    /// <summary>Helper to put the caret somewhere, taking the selection along (shift is held) or dropping it.</summary>
    private void MoveCaret(int to, bool selecting)
    {
        caret = Math.Clamp(to, 0, text.Length);
        if (!selecting)
            anchor = caret;

        blink = 0.0f;
    }

    /// <summary>Helper to find where the word before or after a place starts. Across the spaces next to it, then across the word.</summary>
    private int WordFrom(int from, int direction)
    {
        int at = from;

        if (direction < 0)
        {
            while (at > 0 && char.IsWhiteSpace(text[at - 1])) at--;
            while (at > 0 && !char.IsWhiteSpace(text[at - 1])) at--;
        }
        else
        {
            while (at < text.Length && !char.IsWhiteSpace(text[at])) at++;
            while (at < text.Length && char.IsWhiteSpace(text[at])) at++;
        }

        return at;
    }

    /// <summary>Reports the text as entered, the way pressing enter does.</summary>
    public void Submit()
    {
        OnSubmitted?.Invoke(Text);
        InvokeScript(submittedHandler, new StringValue(Text));
    }

    private void Changed()
    {
        // The caret stays lit while typing.
        blink = 0.0f;

        if (!ReadOnly && IsShownInHierarchy)
            GameEngine.Instance?.WindowManager?.NoteInput();

        TextChanged();

        OnChanged?.Invoke(Text);
        InvokeScript(changedHandler, new StringValue(Text));
    }

    /// <summary>Called whenever typing changes the text, for text boxes that make something of it.</summary>
    protected virtual void TextChanged()
    { }

    public override void OnComposition(string text, int cursor, int length)
    {
        if (ReadOnly)
            return;

        compositionText = text ?? string.Empty;
        compositionCursor = Math.Clamp(cursor, 0, compositionText.Length);
        compositionLength = Math.Clamp(length, 0, compositionText.Length - compositionCursor);
        compositionReplacement = null;
        blink = 0.0f;
    }

    public override void OnFocusLost()
    {
        base.OnFocusLost();
        ClearComposition();
    }

    private void ClearComposition()
    {
        compositionText = string.Empty;
        compositionCursor = compositionLength = 0;
        compositionReplacement = null;
    }

    private protected override void ApplyTextInput(TextInputEdit edit)
    {
        if (ReadOnly || Secret || text != edit.Expected.Committed || ContextSelection() != edit.Expected.CommittedSelection)
            return;

        if (!edit.Replacement.IsFound)
        {
            if (edit.Mark is { } mark)
            {
                OnComposition(mark.Text, mark.Selection.Start, mark.Selection.Length);
                compositionReplacement = mark.Replacement;
            }
            else
            {
                ClearComposition();
            }
            return;
        }

        ClearComposition();
        var target = edit.Replacement;
        int room = Math.Max(0, MaxLength - (text.Length - target.Length));
        var accepted = new System.Text.StringBuilder(Math.Min(room, edit.Text.Length));
        foreach (var rune in edit.Text.EnumerateRunes())
        {
            if (rune.Value is '\r' or '\n')
                break;
            int width = rune.Utf16SequenceLength;
            if (System.Text.Rune.GetUnicodeCategory(rune) is System.Globalization.UnicodeCategory.Control
                or System.Globalization.UnicodeCategory.PrivateUse)
                continue;
            if (accepted.Length + width > room)
                break;
            string scalar = rune.ToString();
            if (AllowedCharacters is null || scalar.All(AllowedCharacters.Contains))
                accepted.Append(scalar);
        }

        if (accepted.Length == 0 && edit.Text.Length > 0)
            return;

        text = string.Concat(text.AsSpan(0, target.Start), accepted.ToString(), text.AsSpan(target.End));
        caret = anchor = target.Start + accepted.Length;
        Changed();
    }

    protected internal override bool OnEscape() => TakeKey?.Invoke(UIKeyboard.ESCAPE) == true || base.OnEscape();

    protected internal override void OnTextInput(char character)
    {
        ClearComposition();

        if (TakeKey?.Invoke(character) == true)
            return;

        switch (character)
        {
            case UIKeyboard.BACKSPACE:
                Backspace();
                break;
            case UIKeyboard.DELETE:
                Delete();
                break;
            case UIKeyboard.WORD_BACKSPACE:
                if (!HasSelection) anchor = WordFrom(caret, -1);
                RemoveSelection();
                break;
            case UIKeyboard.WORD_DELETE:
                if (!HasSelection) anchor = WordFrom(caret, 1);
                RemoveSelection();
                break;
            case UIKeyboard.ENTER:
                Submit();
                break;

            // A Mac's control keys (see UIKeyboard.CocoaMeaning), a line having one line to open there is nothing for O
            case UIKeyboard.KILL_LINE:
                if (!ReadOnly && !Secret && caret < text.Length)
                {
                    UIKeyboard.KillBuffer = text[caret..];
                    anchor = text.Length;
                    RemoveSelection();
                }
                break;
            case UIKeyboard.YANK:
                if (UIKeyboard.KillBuffer.Length > 0) Insert(UIKeyboard.KillBuffer);
                break;
            case UIKeyboard.TRANSPOSE:
                if (!ReadOnly && text.Length >= 2 && caret > 0)
                {
                    int at = caret == text.Length ? caret - 1 : caret;
                    text = string.Concat(text.AsSpan(0, at - 1), text.AsSpan(at, 1), text.AsSpan(at - 1, 1), text.AsSpan(at + 1));
                    caret = anchor = at + 1;
                    Changed();
                }
                break;
            case UIKeyboard.OPEN_LINE:
                break;

            // The focus and what is open are the compositor's to deal with, see UICompositor.RouteKeyboard
            case UIKeyboard.TAB or UIKeyboard.SHIFT_TAB or UIKeyboard.ESCAPE or UIKeyboard.PASTE:
                break;

            case UIKeyboard.SELECT_ALL:
                SelectAll();
                break;
            case UIKeyboard.COPY:
                if (HasSelection && !Secret) UIKeyboard.Copy(Selection);
                break;
            case UIKeyboard.CUT:
                if (HasSelection && !Secret) UIKeyboard.Copy(Selection);
                RemoveSelection();
                break;

            // Without shift an arrow on a selection lands on the end of it the arrow points at
            case UIKeyboard.LEFT:
                MoveCaret(HasSelection ? SelectionStart : caret - 1, false);
                break;
            case UIKeyboard.RIGHT:
                MoveCaret(HasSelection ? SelectionEnd : caret + 1, false);
                break;
            case UIKeyboard.SELECT_LEFT:
                MoveCaret(caret - 1, true);
                break;
            case UIKeyboard.SELECT_RIGHT:
                MoveCaret(caret + 1, true);
                break;
            case UIKeyboard.WORD_LEFT or UIKeyboard.SELECT_WORD_LEFT:
                MoveCaret(WordFrom(caret, -1), character == UIKeyboard.SELECT_WORD_LEFT);
                break;
            case UIKeyboard.WORD_RIGHT or UIKeyboard.SELECT_WORD_RIGHT:
                MoveCaret(WordFrom(caret, 1), character == UIKeyboard.SELECT_WORD_RIGHT);
                break;
            case UIKeyboard.HOME or UIKeyboard.SELECT_HOME:
                MoveCaret(0, character == UIKeyboard.SELECT_HOME);
                break;
            case UIKeyboard.END or UIKeyboard.SELECT_END:
                MoveCaret(text.Length, character == UIKeyboard.SELECT_END);
                break;

            default:
                // The keys only an editor of more than one line knows about (up, down, undo) type nothing here, whoever
                // put the box in front of a list gets them
                if (!UIKeyboard.IsEditingKey(character))
                    Insert(character);
                else
                    OnKey?.Invoke(character);
                break;
        }
    }

    /// <summary>
    /// Helper to find which gap between two characters is nearest to a point, going by where the text was last drawn.
    /// Single-pass O(N) advance + kerning accumulation matching <see cref="UIFont.Measure(ReadOnlySpan{char}, float, bool)"/>.
    /// </summary>
    private int CaretAt(Vector2 point)
    {
        if (paintedSkin is not { } skin || text.Length == 0)
            return 0;

        UIFont font = skin.Font;
        ReadOnlySpan<char> shown = Shown;
        float wanted = point.X - textLeft;
        float before = 0.0f;
        char previous = '\0';

        for (int i = 0; i < shown.Length; i++)
        {
            char current = shown[i];
            font.Resolve(current, out var glyph);
            float step = glyph.XAdvance;
            if (i > 0)
                step += font.Kerning(previous, current);

            float after = before + step * textScale;

            // Nearer to the gap in front of this character than to the one behind it
            if (wanted < (before + after) * 0.5f)
                return i;

            before = after;
            previous = current;
        }

        return shown.Length;
    }

    protected internal override void OnPointerDown(Vector2 point)
    {
        pressedButton = HasButton && ButtonBounds.Contains(point);
        if (pressedButton)
        {
            // The press was for the button and not for typing, the box doesn't keep the keyboard for it
            Unfocus();
            PressButton();
            return;
        }

        // A second press on the same place soon after the first is the word there, and a drag from it goes word by word
        int at = CaretAt(point);
        double now = System.Environment.TickCount64 / 1000.0;
        if (now - lastPress < DOUBLE_CLICK && at == lastPressAt)
        {
            var (start, end) = RunAt(at);
            anchor = start;
            MoveCaret(end, true);
            wordDrag = (start, end);
            lastPress = -1.0;
            return;
        }

        lastPress = now;
        lastPressAt = at;
        wordDrag = null;
        MoveCaret(at, false);
    }

    protected internal override void OnPointerDrag(Vector2 point)
    {
        if (pressedButton)
            return;

        if (wordDrag is not { } word)
        {
            MoveCaret(CaretAt(point), true);
            return;
        }

        // Whole words from the one the double click picked, which stays in, to the one under the pointer
        var (start, end) = RunAt(CaretAt(point));
        anchor = start < word.Start ? word.End : word.Start;
        MoveCaret(start < word.Start ? start : Math.Max(end, word.End), true);
    }

    protected internal override void OnPointerUp(Vector2 point)
    {
        base.OnPointerUp(point);
        wordDrag = null;
    }

    // How soon a second press has to come to be a double click, in seconds
    private const double DOUBLE_CLICK = 0.4;
    private double lastPress = -1.0;
    private int lastPressAt;
    private (int Start, int End)? wordDrag;

    /// <summary>The word at a place, or the run of whatever else that isn't a space.</summary>
    private (int Start, int End) RunAt(int at)
    {
        if (text.Length == 0)
            return (0, 0);

        int probe = Math.Clamp(at, 0, text.Length - 1);
        bool word = UITextDocument.IsWordChar(text[probe]);
        int start = probe, end = probe;
        while (start > 0 && UITextDocument.IsWordChar(text[start - 1]) == word && !char.IsWhiteSpace(text[start - 1])) start--;
        while (end < text.Length && UITextDocument.IsWordChar(text[end]) == word && !char.IsWhiteSpace(text[end])) end++;
        return (start, end);
    }

    protected override void Update(float dt)
    {
        // Lit and still with the UI's motion turned off, a caret that blinks is motion too
        bool still = MotionSpeed <= 0.0f;
        blink = still || Horizon.Engine.GameEngine.Instance?.WindowManager is { IsFocused: false } ? 0.0f : (blink + dt) % (BLINK_INTERVAL * 2.0f);
        if (!still && IsFocused && Horizon.Engine.GameEngine.Instance?.WindowManager is { IsFocused: true } blinkingWindow)
            blinkingWindow.RequestTickIn(BLINK_INTERVAL - blink % BLINK_INTERVAL);
    }

    protected override Vector2 Measure(UISkin skin)
    {
        float scale = TextScale > 0.0f ? TextScale : skin.TextScale;
        return new Vector2(DEFAULT_WIDTH, skin.Font.LineHeight * scale) + Padding.Total;
    }

    protected override long PaintVersion
    {
        get
        {
            // Focused textboxes blink, report IME rects, and call ShowingFocus(); keep painting while focused or before first paint.
            if (paintedSkin is null || (EnabledInHierarchy && IsFocused))
                return -1;

            var hash = new HashCode();
            hash.Add(style);
            hash.Add(Bare);
            hash.Add(TextWhileTyped);
            hash.Add(LeadIcon);
            hash.Add(ButtonLabel);
            hash.Add(ButtonOnRight);
            hash.Add(ButtonWidth);
            hash.Add(Secret);
            hash.Add(TextScale);
            hash.Add(Padding);
            hash.Add(IsSelected);
            hash.Add(System.Runtime.CompilerServices.RuntimeHelpers.GetHashCode(Shown));
            hash.Add(System.Runtime.CompilerServices.RuntimeHelpers.GetHashCode(Resolve(Placeholder)));
            if (HasButton && IsHovered && Module is { } module)
                hash.Add(ButtonBounds.Contains(module.ToLocal(module.Compositor.Pointer.Position)));
            return hash.ToHashCode() & 0x7FFFFFFF;
        }
    }

    protected override void Paint(UIDrawList list)
    {
        UISkin skin = list.Skin;

        bool enabled = EnabledInHierarchy;
        bool focused = enabled && IsFocused;
        if (!focused)
        {
            ClearComposition();
            ClearTextInput();
        }
        else if (ReadOnly || Secret)
            ClearTextInput();
        if (focused)
            ShowingFocus();
        Vector4 tint = enabled ? Vector4.One : skin.DisabledTint;
        float scale = TextScale > 0.0f ? TextScale : skin.TextScale;

        // Art that isn't the colour the skin writes on says what to write on it in
        Vector4 ink = skin.TextColor;
        float rim = 0.0f;

        // A skin without art for it gets a flat box with an outline that lights up with the focus.
        if ((focused && skin.TryGetRegion(focusedStyle, out var art)) || skin.TryGetRegion(style, out art))
        {
            list.NineSlice(art, Bounds, tint);
            ink = art.TextOr(ink);

            // Art with a thick rim (a plank frame) has what is typed start inside of it, not on it
            rim = art.Border.Left * art.Scale + 3.0f;
        }
        else if (!Bare && !list.Surface(style, !enabled ? UISurfaceState.Disabled : focused ? UISurfaceState.Selected
            : IsHovered ? UISurfaceState.Hover : UISurfaceState.Normal, Bounds))
        {
            UISkinTokens tokens = skin.Tokens;
            UISurfaceRecipe field = tokens.ResolveSurface(UISurfaceRole.Field);
            list.Box(Bounds, field.Fill * tint);
            // always there, see-through when not lit, or the quads after it shift (ToggleButton has why)
            list.Box(Bounds, skin.HoverColor * new Vector4(1.0f, 1.0f, 1.0f, enabled && IsHovered && !focused ? 0.4f : 0.0f));

            // A hairline rim, and while it's typed in a crisp line in the accent, the one ring whatever has the keyboard
            // gets. It was a thick frame of gold, which shouted, and then a soft ring round the outside of the line as well,
            // two rings where a tree's row had one. The soft one's quad is still painted, see-through, so the quads after
            // it don't shift
            float ring = tokens.Metrics.FocusRingWidth;
            list.RoundOutline(Bounds.Shrink(new UIEdges(-ring)), tokens.Metrics.RadiusMd + ring, ring, skin.HighlightColor with { W = 0.0f });
            list.Frame(Bounds, tokens.Metrics.BorderWidth, focused ? skin.HighlightColor with { W = 0.85f } : field.Border.W > 0.0f ? field.Border * tint : skin.HoverColor);
        }

        UIRect content = Bounds.Shrink(new UIEdges(MathF.Max(Padding.Left, rim), Padding.Top, MathF.Max(Padding.Right, rim), Padding.Bottom));
        bool empty = Text.Length == 0;

        // The icon in front, as tall as a line of what is typed and a little quieter than it
        if (LeadIcon.Length > 0)
        {
            float side = MathF.Min(content.Height, skin.Font.LineHeight * scale);
            var icon = new UIRect(new Vector2(content.Min.X, content.Center.Y - side * 0.5f), new Vector2(content.Min.X + side, content.Center.Y + side * 0.5f));
            list.Symbol(LeadIcon, icon, ink with { W = ink.W * 0.6f } * tint);
            content = new UIRect(new Vector2(icon.Max.X + side * 0.5f, content.Min.Y), content.Max);
        }

        // The button takes its end of the box, the text has the rest
        if (HasButton)
        {
            UIRect button = ButtonBounds;
            bool over = enabled && IsHovered && Module is { } module && button.Contains(module.ToLocal(module.Compositor.Pointer.Position));

            UIRect face = button.Shrink(new UIEdges(3.0f));
            list.Box(face, (over ? skin.HoverColor : skin.ControlColor with { W = skin.ControlColor.W * 0.35f }) * tint);
            list.Text(Resolve(ButtonLabel), face, Origin.Center, scale, ink * tint, markup: false);

            content = ButtonOnRight
                ? new UIRect(content.Min, new Vector2(MathF.Min(content.Max.X, button.Min.X - 4.0f), content.Max.Y))
                : new UIRect(new Vector2(MathF.Max(content.Min.X, button.Max.X + 4.0f), content.Min.Y), content.Max);
        }

        // Text somebody typed is shown as typed, tags and all.
        float width = empty ? 0.0f : skin.Font.Measure(Shown, scale, markup: false).X;
        float caretX = Offset(skin, scale, caret);

        // Text that has outgrown the box is scrolled just far enough to keep the caret, where the typing happens,
        // in view. One that isn't being typed in shows its end, which is where it will be typed in next
        if (!focused)
            scroll = MathF.Max(0.0f, width - content.Width);
        else if (caretX - scroll > content.Width - 2.0f)
            scroll = caretX - content.Width + 2.0f;
        else if (caretX < scroll)
            scroll = caretX;

        scroll = Math.Clamp(scroll, 0.0f, MathF.Max(0.0f, width - content.Width + 2.0f));

        UIRect line = new(content.Min - Vector2.UnitX * scroll, content.Max);

        // For finding the caret under the pointer later
        (paintedSkin, textLeft, textScale) = (skin, line.Min.X, scale);

        // Clip horizontally to the padded text slot while giving single-line descenders full inner height inside the rim.
        float clipMinY = MathF.Min(Bounds.Min.Y + 1.0f, Bounds.Center.Y);
        float clipMaxY = MathF.Max(Bounds.Max.Y - 1.0f, Bounds.Center.Y);
        var textClip = new UIRect(new Vector2(content.Min.X, clipMinY), new Vector2(content.Max.X, clipMaxY));
        float lineHeight = skin.Font.LineHeight * scale;
        float bandMinY = MathF.Max(clipMinY, MathF.Min(content.Min.Y, content.Center.Y - lineHeight * 0.5f));
        float bandMaxY = MathF.Min(clipMaxY, MathF.Max(content.Max.Y, content.Center.Y + lineHeight * 0.5f));

        list.PushClip(textClip);

        if (focused && HasSelection)
        {
            float from = line.Min.X + Offset(skin, scale, SelectionStart), to = line.Min.X + Offset(skin, scale, SelectionEnd);
            list.Rect(new UIRect(new Vector2(from, bandMinY), new Vector2(to, bandMaxY)), skin.Palette.Selection);
        }

        // The placeholder stays until something is typed, the caret sitting in front of it, an empty box with the
        // keyboard said nothing about what it was for. Too long for the box and not being typed in, its end is shown with
        // dots in front, where the path along the top of a file dialog started on half a letter
        // A box with something said over it (a path's crumbs) shows its text only while it's typed in
        bool hasComposition = focused && compositionText.Length > 0;
        bool shown = focused || !TextWhileTyped;
        if (shown && !empty && !focused && width > content.Width)
            list.Text(Tail(skin, scale, content.Width - 4.0f), content, Origin.Left, scale, ink * tint, markup: false);
        else if (shown && !empty)
            list.Text(Shown, line, Origin.Left, scale, ink * tint, markup: false);
        else if (shown && !hasComposition)
            list.Text(Resolve(Placeholder), line, Origin.Left, scale, PlaceholderInk(skin, ink) * tint);

        if (hasComposition)
        {
            float compX = line.Min.X + Offset(skin, scale, compositionReplacement?.Start ?? SelectionStart);
            float compWidth = skin.Font.Measure(compositionText, scale, markup: false).X;
            var compRect = new UIRect(new Vector2(compX, content.Min.Y), new Vector2(compX + compWidth + 4.0f, content.Max.Y));
            list.Rect(compRect, skin.FieldColor);
            float markedCaret = compX + skin.Font.Measure(compositionText.AsSpan(0, compositionCursor), scale, markup: false).X;
            if (compositionLength > 0)
            {
                float selectionEnd = compX + skin.Font.Measure(compositionText.AsSpan(0, compositionCursor + compositionLength), scale, markup: false).X;
                list.Rect(new UIRect(new Vector2(markedCaret, bandMinY), new Vector2(selectionEnd, bandMaxY)), skin.Palette.Selection);
            }
            list.Text(compositionText, compRect, Origin.Left, scale, ink * tint, markup: false);
            if (compositionLength == 0)
                list.Rect(new UIRect(new Vector2(markedCaret, bandMinY), new Vector2(markedCaret + 2, bandMaxY)), ink);
            list.Rect(new UIRect(new Vector2(compX, bandMinY + 1.0f), new Vector2(compX + MathF.Max(compWidth, 4.0f), bandMinY + 2.5f)), skin.HighlightColor);
        }
        list.PopClip();

        if (focused)
        {
            float x = Math.Clamp(line.Min.X + caretX, content.Min.X, content.Max.X) - (empty && !hasComposition ? 3.0f : 0.0f);
            if (!ReadOnly && !Secret)
                CaptureTextInput(skin, scale, line.Min.X, bandMinY, bandMaxY, x);
            else if (Secret && !ReadOnly)
                ReportTextInputRect(new UIRect(new Vector2(x, bandMinY), new Vector2(x + 2.0f, bandMaxY)));
            if (!hasComposition && blink < BLINK_INTERVAL)
                list.Rect(new UIRect(new Vector2(x, bandMinY), new Vector2(x + 2.0f, bandMaxY)), ink);
        }

        if (!focused)
            PaintSelection(list);
    }

    private TextInputRange ContextSelection() =>
        TextInputState.Clip(text, 0, new TextInputRange(SelectionStart, SelectionEnd - SelectionStart));

    private void CaptureTextInput(UISkin skin, float scale, float left, float bottom, float top, float caretX)
    {
        if (!TryTextInputTransform(out var transform))
            return;

        var key = (text, SelectionStart, SelectionEnd, compositionText, compositionCursor, compositionLength,
            compositionReplacement, skin, scale, left, bottom, top, transform, LastTextInputEdit);
        if (TextContext is not null && lastTextContext == key)
            return;

        lastTextContext = key;
        TextInputRange selection = ContextSelection();
        TextInputRange target = compositionReplacement ?? selection;
        TextInputMark? mark = compositionText.Length > 0
            ? new TextInputMark(target, compositionText, new TextInputRange(compositionCursor, compositionLength)) : null;

        TextInputLine? markedLine = null;
        if (mark.HasValue)
        {
            caretX = left + Offset(skin, scale, target.Start);
            markedLine = transform.Line(target.Start, caretX, top, top - bottom, compositionText, skin.Font, scale);
            caretX += skin.Font.Measure(compositionText.AsSpan(0, compositionCursor), scale, markup: false).X;
        }

        var rect = new UIRect(new Vector2(caretX, bottom), new Vector2(caretX + 2, top));
        var row = transform.Line(0, left, top, top - bottom, text, skin.Font, scale);
        PublishTextInput(new TextInputState(0, text, selection, mark), transform.Rect(rect), [row], markedLine);
    }

    // How far into the text a gap between two characters is drawn
    private float Offset(UISkin skin, float scale, int index) =>
        index <= 0 ? 0.0f : skin.Font.Measure(Shown.AsSpan(0, Math.Min(index, text.Length)), scale, markup: false).X;

    protected override void DefineScript()
    {
        base.DefineScript();

        Expose("text", () => Text, value => Text = value);
        Expose("placeholder", () => Placeholder, value => Placeholder = value);
        Expose("text_scale", () => TextScale, value => TextScale = value);
        Expose("max_length", () => MaxLength, value => MaxLength = (int)value);
        Expose("style", () => Style, value => Style = value);
        Expose("on_changed", () => changedHandler ?? new NullValue(), value => changedHandler = value);
        Expose("on_submitted", () => submittedHandler ?? new NullValue(), value => submittedHandler = value);
        Expose("button", () => ButtonLabel, value => ButtonLabel = value);
        Expose("button_side", () => ButtonOnRight ? "right" : "left", value => ButtonOnRight = value == "right");
        Expose("button_width", () => ButtonWidth, value => ButtonWidth = MathF.Max(0.0f, value));
        Expose("on_button", () => buttonHandler ?? new NullValue(), value => buttonHandler = value);
    }

    // The end of the text with dots in front, as much of it as fits, kept until the text, room, font or scale changes
    private const string CUT = "...";
    private string? tailOf;
    private float tailRoom;
    private UIFont? tailFont;
    private float tailScale;
    private string tail = string.Empty;

    private string Tail(UISkin skin, float scale, float room)
    {
        if (ReferenceEquals(tailOf, Shown) && tailRoom == room
            && ReferenceEquals(tailFont, skin.Font) && tailScale == scale)
            return tail;

        // The fewest letters cut off the front for the rest to fit after the dots
        float dots = skin.Font.Measure(CUT, scale, markup: false).X;
        int low = 1, high = Shown.Length;
        while (low < high)
        {
            int middle = (low + high) / 2;
            if (dots + skin.Font.Measure(Shown.AsSpan(middle), scale, markup: false).X <= room)
                high = middle;
            else
                low = middle + 1;
        }

        (tailOf, tailRoom, tailFont, tailScale, tail) = (Shown, room, skin.Font, scale, CUT + Shown[low..]);
        return tail;
    }

    /// <summary>
    /// Helper method for what a placeholder is written in, the skin's quiet text when the box writes in the skin's
    /// text, and the box's own ink seen through when it writes in something else (the art said, or the layout).
    /// </summary>
    private static Vector4 PlaceholderInk(UISkin skin, Vector4 ink) =>
        ink == skin.TextColor || ink == skin.ControlTextColor ? skin.DimTextColor : ink * new Vector4(1.0f, 1.0f, 1.0f, 0.45f);
}
