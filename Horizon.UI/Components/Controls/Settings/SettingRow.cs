using System.Numerics;

using Horizon.Core.Tweening;
using Horizon.HIDL.Runtime;
using Horizon.Rendering;
using Horizon.UI.Drawing;

namespace Horizon.UI.Components;

/// <summary>
/// A setting on a <see cref="SettingsPage"/>, its name with its key small and dim after it and a reset beside them while
/// it is changed, the sentence of what it does, and what sets it. On a page wide enough a toggle, a choice, a number or a
/// line of text sits in a column of its own down the right the way VS Code has them, and anything with buttons or a list
/// of choices goes on a line under the sentence. Lit under the pointer, a line in the accent down its left edge while it
/// differs from its default value. A row that hangs off a switch (<see cref="UISetting.DependsOn"/>) is in a little and fades
/// while the switch is off. A right click has its reset and its key copied.
/// </summary>
internal sealed partial class SettingRow : StackPanel
{
    private const float PAD = 10.0f, TYPED_AFTER = 0.6f, BUTTON_COLUMN = 440.0f;

    // A style no skin has art for, so a value that is only read is never drawn in a box of the skin's
    private const string READ_ONLY_STYLE = "textbox_read_only";

    // The column down the right what sets it goes in, the gap before it and the most the sentence on the left runs to.
    // Across the whole of a wide row a sentence was too long a line to read
    private const float CONTROL_COLUMN = 300.0f, COLUMN_GAP = 24.0f, HELP_MOST = 640.0f;

    // The least the left column can be before the row gives up on two columns and puts what sets it under the sentence
    private const float LEAST_TEXT = 300.0f;

    // How far in a row that hangs off another one is, and how faint its sentence and what sets it are while that's off.
    // At half it was near enough gone, and it can still be set
    private const float INDENT = 18.0f, DIMMED = 0.65f;

    // How wide a number's box is in the column down the right, its range and unit in front of it
    private const float NUMBER_WIDTH = 120.0f;

    // Those as big as the page is zoomed, a page made bigger on a big screen has its columns grow with its text
    private float ButtonColumn => BUTTON_COLUMN * page.ZoomNow;
    private float ControlColumn => page.CompactRows ? MathF.Min(220.0f * page.ZoomNow, (Size.X - Padding.Total.X) * 0.58f) : CONTROL_COLUMN * page.ZoomNow;
    private float ColumnGap => (page.CompactRows ? 12.0f : COLUMN_GAP) * page.ZoomNow;
    private float HelpMost => HELP_MOST * page.ZoomNow;
    private float LeastText => (page.CompactRows ? 100.0f : LEAST_TEXT) * page.ZoomNow;
    private float NumberWidth => NUMBER_WIDTH * page.ZoomNow;

    // How faint its key is after its name
    private const float KEY_FAINT = 0.55f;

    // How round its corners are, the pointer's light, the keyboard's and the flash alike
    private const float ROUND = 6.0f;

    // How long the flash of a row gone to takes to fade, and how strong the accent is at its brightest
    private const float FLASH_TIME = 0.8f, FLASH_STRENGTH = 0.3f;

    // How strong the keyboard's wash over the whole row is, the same for every kind of row, and the faint tint of the line
    // of pairs or of a list the keyboard is on inside it
    private const float FOCUS_WASH = 0.06f, FOCUSED_LINE = 0.05f;

    private readonly SettingsPage page;
    private readonly Button reset;

    // Its name, its key after it and the sentence under them, rewritten with what a search found lit in them
    private readonly RowTitle name;
    private readonly Label key;
    private readonly HelpLabel? help;

    // The page's note under the name, when the row is too narrow for its pill beside the name
    private readonly NoteLineLabel noteLine;
    private string lit = string.Empty;

    // The switch for a Flag row (when not ButtonsOnly), toggled by clicking anywhere on the row outside reset/toggle
    private ToggleButton? flagToggle;
    private bool rowPressActive;

    // After its key, the keyword or choice a search found it by when that's nowhere it shows, and the note the page has
    // for it (set by the other scope), each a little pill and hidden while there's nothing to say
    private readonly RowPill foundBy;
    private readonly RowPill note;
    private string? foundByText, noteText;

    // What the top line has for the name once its key and reset have their room, the pills take theirs out of it
    private readonly float nameRoom;

    // How far into its flash it is, 1 as it's gone to and 0 once it's faded
    private float flash;
    private Action<IRuntimeValue?> show = _ => { };
    private bool modified;
    private string? typed;
    private float typedFor;

    // Where its name and sentence go and how wide they are, the row itself or its left column. The sentence stops at
    // HELP_MOST however wide the column, the room past it goes between the sentence and the control
    private readonly StackPanel text;
    private readonly float textWidth, helpWidth;

    // Whether what sets it is in the column down the right, rather than on a line under the sentence
    private readonly bool sideways;

    // How far in it is, 0 for a row that hangs off nothing
    private readonly float indent;

    // What fades while the switch it hangs off is off, its sentence and what sets it
    private readonly List<UIComponent> faded = [];
    private bool dimmed;

    public UISetting Setting { get; }

    protected override bool HitTestVisible => true;

    public SettingRow(SettingsPage page, UISetting setting, float width)
    {
        this.page = page;
        Setting = setting;
        Spacing = 4.0f;
        Anchor = Origin.TopLeft;
        Pivot = Origin.TopLeft;

        // As wide as it was given whatever is in it, so nothing it shows or hides moves it about
        Size = new Vector2(width, 0.0f);
        indent = setting.DependsOn.Length > 0 ? INDENT : 0.0f;
        Padding = new UIEdges(PAD + 4.0f + indent, page.CompactRows ? 6.0f : PAD, PAD, page.CompactRows ? 6.0f : PAD);
        if (page.CompactRows)
            Tooltip = setting.Help;
        float full = width - PAD * 2.0f - 4.0f;
        float inner = full - indent;

        // Two columns when there's room and it's something that sits in one, the controls of every row lined up on the
        // row's right edge whether a row is in a little or not. The left column takes all the room the control's column
        // leaves, the sentence in it stops at HELP_MOST and the space past that is between the sentence and the control
        sideways = Sideways(setting) && full - ControlColumn - ColumnGap >= LeastText;
        if (sideways)
        {
            textWidth = inner - ControlColumn - ColumnGap;
            helpWidth = MathF.Min(HelpMost - indent, textWidth);
            var body = Add(new StackPanel { Direction = UIDirection.Horizontal, Spacing = ColumnGap, Anchor = Origin.TopLeft, Pivot = Origin.TopLeft });
            text = body.Add(new StackPanel { Spacing = 4.0f, Anchor = Origin.Top, Pivot = Origin.Top, Size = new Vector2(textWidth, 0.0f) });
            var column = body.Add(new StackPanel { Spacing = 4.0f, Anchor = Origin.Top, Pivot = Origin.Top, Size = new Vector2(ControlColumn, 0.0f) });

            // Against the column's right edge, so a toggle, a number and a dropdown all end where the row does
            line = column.Add(new StackPanel { Direction = UIDirection.Horizontal, Spacing = 8.0f, Anchor = Origin.Right, Pivot = Origin.Right });
            faded.Add(column);
        }
        else
        {
            text = this;
            textWidth = inner;
            helpWidth = MathF.Min(HelpMost - indent, inner);
        }

        // Its name, its key small after it and its reset after those, the section is the heading over it (and over what
        // a search leaves). The key's always there, even when it reads the same as the name, it's what the file has
        var top = text.Add(new StackPanel { Direction = UIDirection.Horizontal, Spacing = 8.0f, Anchor = Origin.Left, Pivot = Origin.Left });
        float side = MathF.Max(26.0f, page.RowTitleScale + 10.0f);
        bool showKey = !page.CompactRows && !page.NarrowRows;
        float keyRoom = showKey ? MathF.Min(textWidth * 0.4f, Room(setting.Key)) : 0.0f;
        nameRoom = textWidth - side - 8.0f - keyRoom - 8.0f;
        name = top.Add(new RowTitle(this, nameRoom) { Text = $"[b]{UIRichText.Literal(setting.Title)}[/b]", TextScale = page.RowTitleScale, Align = Origin.Left, Size = new Vector2(0.0f, page.RowControlHeight) });
        key = top.Add(new RowTitle(this, keyRoom) { Text = UIRichText.Literal(setting.Key), Visible = showKey, TextScale = page.RowBodyScale * 0.85f, Align = Origin.Left, Opacity = KEY_FAINT, Size = new Vector2(0.0f, page.RowControlHeight) });
        foundBy = top.Add(new RowPill(this, textWidth * 0.3f, accent: false) { TextScale = page.RowBodyScale * 0.85f, Align = Origin.Center, Visible = false });
        note = top.Add(new RowPill(this, textWidth * 0.3f, accent: true) { TextScale = page.RowBodyScale * 0.85f, Align = Origin.Center, Visible = false });

        // The glyph as big as the name, it was a speck beside it
        reset = top.Add(new RowButton(this)
        {
            Icon = "discard",
            Size = new Vector2(side, side),
            LabelScale = page.RowTitleScale,
            Style = "button_flat",
            Animated = false,
            Tooltip = page.Texts.ResetToDefault,
            OnPressed = () => page.ResetPressed(setting.Key)
        });

        // Straight after the name, before the key: the key only shows while the row's looked at, and a reset after its
        // empty room sat a gap away from the name it's for
        top.MoveChild(reset, 1);

        // The pills after the name too, and the key last. Its room is kept while it's hidden, and a pill after the empty
        // room floated off on its own a key's width from the row it was about
        top.MoveChild(key, top.Children.Count - 1);

        // The note on a line of its own under the name, for a row too narrow to have it beside the name (see FitName)
        noteLine = text.Add(new NoteLineLabel(this) { Wrap = true, TextScale = page.RowBodyScale * 0.85f, Align = Origin.TopLeft, Anchor = Origin.Left, Pivot = Origin.Left, Size = new Vector2(textWidth, 0.0f), Visible = false });

        // Its first sentence, what it does in a line, and all it says when the pointer rests on it. Three lines of what wins
        // over it and when, down every row, made the page a wall to read. A search that finds a word only in the rest
        // shows the rest (see Highlight)
        if (setting.Help.Length > 0 && !page.CompactRows)
        {
            shortHelp = FirstSentence(setting.Help);
            help = text.Add(new HelpLabel(this) { Text = UIRichText.Literal(shortHelp), Tooltip = shortHelp.Length < setting.Help.Length ? setting.Help : string.Empty, Wrap = true, TextScale = page.RowBodyScale, Align = Origin.TopLeft, Anchor = Origin.Left, Pivot = Origin.Left, Size = new Vector2(helpWidth, 0.0f) });
            faded.Add(help);
        }

        // Under the sentence, what sets it and its buttons on one line, a slider with the number it's at beside it. A list
        // of choices makes lines of its own
        if (!sideways && (setting.Kind is not (UIFormKind.Flags or UIFormKind.Pairs or UIFormKind.List or UIFormKind.Cards) || setting.Buttons is { Length: > 0 }))
        {
            line = Add(new StackPanel { Direction = UIDirection.Horizontal, Spacing = 8.0f, Anchor = Origin.Left, Pivot = Origin.Left });
            faded.Add(line);
        }

        // What sets it as wide as the row has left once its buttons have their room, a box with three buttons after it
        // ran off the end of the row and cut the last of them to its first two letters
        float[] widths = [.. (setting.Buttons ?? []).Select(label => MathF.Max(90.0f, label.Length * 8.5f + 28.0f))];
        float buttonsTake = widths.Sum() + 8.0f * widths.Length;

        // Rows with a few buttons keep them in a column of one width, so the first of them sits at the same x down the
        // page whether a row has two or three. Sized to the room it left they wandered by a few pixels row to row
        if (widths.Length > 1)
            buttonsTake = MathF.Max(buttonsTake, ButtonColumn);
        float room = sideways ? ControlColumn : setting.Kind switch
        {
            UIFormKind.Cards => inner,
            UIFormKind.Pairs or UIFormKind.List => MathF.Max(240.0f, helpWidth),
            _ => Math.Clamp(inner - buttonsTake, 160.0f, 420.0f)
        };
        show = setting.ButtonsOnly ? _ => { } : MakeControl(setting, room);

        for (int i = 0; i < widths.Length; i++)
        {
            int which = i;
            string label = setting.Buttons![i];
            line!.Add(new RowButton(this)
            {
                Label = label,
                Size = new Vector2(widths[i], page.RowControlHeight),
                LabelScale = page.RowBodyScale,
                Animated = false,
                OnPressed = () => page.ButtonPressed(setting.Key, which)
            });
        }

        // A right click anywhere on it, its reset and its key or its line of the file copied, see SettingsPage.MenuOf
        OnContextMenu = point =>
        {
            if (Module is { } module && page.MenuOf(setting.Key) is { } menu)
                ContextMenu.Show(module, point, menu);
        };
    }

    // Whether a setting's control fits the column down the right, anything with buttons or a list of choices doesn't
    private static bool Sideways(UISetting setting) =>
        setting.Kind is UIFormKind.Flag or UIFormKind.Choice or UIFormKind.Number or UIFormKind.Whole or UIFormKind.Text or UIFormKind.Secret
        && setting.Buttons is not { Length: > 0 } && !setting.ButtonsOnly;

    // About how wide a short text is written small after the name, the key and the pills, a little over so it isn't cut
    private float Room(string said) => said.Length * MathF.Max(7.0f, page.RowBodyScale * 0.5f) + 12.0f;

    /// <summary>Whether it was last shown changed, its accent line down the edge on.</summary>
    public bool Modified => modified;

    /// <summary>Whether it's in a little for hanging off another setting.</summary>
    public bool Indented => indent > 0.0f;

    /// <summary>Whether its sentence and what sets it are faint, the switch it hangs off being off. It can still be set.</summary>
    public bool Dimmed
    {
        get => dimmed;
        set
        {
            dimmed = value;
            foreach (UIComponent part in faded)
                part.Opacity = value ? DIMMED : 1.0f;
        }
    }

    /// <summary>The first thing of it the keyboard can go to that isn't its reset, what sets it, null for none.</summary>
    public UIComponent? FirstControl()
    {
        var found = new List<UIComponent>();
        UIModule.CollectFocusable(this, found);
        return found.Find(control => control != reset);
    }

    // Where what sets it goes, the column down the right or a line under the sentence, the row itself for a list of choices
    private Label? status;
    private Button? statusAction;
    private string? statusText;
    internal string? StatusText => statusText;

    private void ShowStatus(string? message)
    {
        if (string.IsNullOrWhiteSpace(message))
            message = null;
        if (message == statusText)
            return;
        statusText = message;
        status ??= Add(new Label
        {
            TextScale = page.RowBodyScale,
            Wrap = true,
            Align = Origin.TopLeft,
            Anchor = Origin.Left,
            Pivot = Origin.Left,
            Size = new Vector2(textWidth, 0.0f)
        });
        status.Text = message is null ? string.Empty : $"$(info) {UIRichText.Literal(message)}";
        status.Visible = message is not null;
    }

    private void ShowStatusAction((string Label, Action Invoke)? action)
    {
        if (action is not { } target || string.IsNullOrWhiteSpace(target.Label))
        {
            if (statusAction is not null)
            {
                statusAction.Visible = false;
                statusAction.OnPressed = null;
            }
            return;
        }

        statusAction ??= Add(new Button
        {
            LabelScale = page.RowBodyScale,
            Anchor = Origin.Left,
            Pivot = Origin.Left,
            Align = Origin.Left,
            Style = "button_flat",
            Animated = false
        });
        statusAction.Label = target.Label;
        statusAction.OnPressed = target.Invoke;
        statusAction.Visible = true;
    }

    private StackPanel? line;

    private T Put<T>(T control) where T : UIComponent => line is not null ? line.Add(control) : Add(control);

    public void Show(IRuntimeValue? value, bool isModified)
    {
        bool wasModified = modified;
        modified = isModified;
        string? disabledReason = page.DisabledReasonOf?.Invoke(Setting.Key);
        Enabled = disabledReason is null;
        reset.Visible = isModified && Enabled;

        // What the reset puts back said on it, only asked for when it becomes modified (its default value doesn't move during a drag)
        if (isModified && (!wasModified || reset.Tooltip.Length == 0))
            reset.Tooltip = page.ResetText(Setting.Key);
        show(value);
        ShowStatus(page.StatusOf?.Invoke(Setting.Key));
        ShowStatusAction(statusText is null ? null : page.StatusActionOf?.Invoke(Setting.Key));
        ShowNote(disabledReason ?? page.NoteOf?.Invoke(Setting.Key), disabledReason ?? page.NoteTipOf?.Invoke(Setting.Key));
    }

    /// <summary>What its note says after its key, null for none.</summary>
    public string? NoteText => noteText;

    /// <summary>What the pill after its key says a search found it by, plain, null for none.</summary>
    public string? FoundByText => foundByText is null ? null : UIRichText.Plain(foundByText);

    /// <summary>Where its note is, empty while it has none.</summary>
    public UIRect NoteBounds => note.Visible ? note.Bounds : default;

    // The page's note for it in its pill, its tooltip with it, hidden for none
    private void ShowNote(string? said, string? tip)
    {
        if (said == noteText && note.Tooltip == (tip ?? string.Empty))
            return;

        noteText = said;
        note.Text = said is null ? string.Empty : $"[color:accent]{UIRichText.Literal(said)}[/color]";
        note.Plain = said;
        note.Tooltip = tip ?? string.Empty;
        note.Visible = said is not null;
        FitName();
    }

    /// <summary>The keyword or choice a search found it by in its pill after the name, markup and all, null for none.</summary>
    public void ShowFoundBy(string? said)
    {
        if (said == foundByText)
            return;

        foundByText = said;
        foundBy.Text = said ?? string.Empty;
        foundBy.Visible = said is not null;
        FitName();
    }

    // The name given what the pills leave of its room, so a pill never pushes the reset past the left column. A note that
    // would leave the name cut short in a narrow row goes on a line of its own under the name instead, all of it.
    // Squeezed in beside the name it read "Copy to ..." and "F...ps", neither of them saying anything
    private void FitName()
    {
        float taken = 0.0f;
        if (foundByText is not null)
            taken += MathF.Min(foundBy.Most, Room(UIRichText.Plain(foundByText)) + RowPill.PAD * 2.0f) + 8.0f;

        bool below = false;
        if (noteText is not null)
        {
            float pill = MathF.Min(note.Most, Room(noteText) + RowPill.PAD * 2.0f) + 8.0f;
            below = nameRoom - taken - pill < Room(Setting.Title);
            if (!below)
                taken += pill;
        }

        note.Visible = noteText is not null && !below;
        noteLine.Visible = noteText is not null && below;
        noteLine.Text = noteText is null ? string.Empty : $"[color:accent]{UIRichText.Literal(noteText)}[/color]";

        name.Most = MathF.Max(60.0f, nameRoom - taken);
    }

    /// <summary>What its name says now, markup and all, for a test to see what a search lit in it.</summary>
    public string TitleText => name.Text;

    /// <summary>Where its name's text is, as wide as what it says.</summary>
    public UIRect TitleBounds => name.Bounds;

    /// <summary>Where its reset is, empty while it has its default value and the reset is hidden.</summary>
    public UIRect ResetBounds => reset.Visible ? reset.Bounds : default;

    /// <summary>What its reset says when the pointer rests on it.</summary>
    public string ResetTooltip => reset.Tooltip;

    /// <summary>Where its sentence is, empty for a row with none.</summary>
    public UIRect HelpBounds => help?.Bounds ?? default;

    /// <summary>Where its key is after its name.</summary>
    public UIRect KeyBounds => key.Bounds;

    /// <summary>What its sentence says now, markup and all, empty for a row with none.</summary>
    public string HelpText => help?.Text ?? string.Empty;

    /// <summary>Its name, key and sentence written again with every word of a search lit in the accent, none for none lit.</summary>
    public void Highlight(string[] words)
    {
        // Rewritten only when the words change, a label lays its text out afresh every time it's given some
        string joined = string.Join('\n', words);
        if (joined == lit)
            return;

        lit = joined;
        KeyLit = words.Any(word => word.Length > 0 && Setting.Key.Contains(word, StringComparison.OrdinalIgnoreCase));
        name.Text = $"[b]{SettingsPage.Highlighted(Setting.Title, words)}[/b]";
        key.Text = SettingsPage.Highlighted(Setting.Key, words);
        if (help is not null)
        {
            // All of it while a word typed is only in the rest, so whatever the search found it by is there to see
            bool rest = words.Any(word => word.Length > 0 && !shortHelp.Contains(word, StringComparison.OrdinalIgnoreCase)
                && Setting.Help.Contains(word, StringComparison.OrdinalIgnoreCase));
            help.Text = SettingsPage.Highlighted(rest ? Setting.Help : shortHelp, words);
        }
    }

    // Whether clicking anywhere on the row (outside its own controls) toggles its boolean switch
    private bool CanToggleRow => flagToggle is not null && EnabledInHierarchy && flagToggle.EnabledInHierarchy;

    protected internal override void OnPointerDown(Vector2 point)
    {
        base.OnPointerDown(point);
        BeginRowTogglePress();
    }

    protected internal override void OnPointerUp(Vector2 point)
    {
        base.OnPointerUp(point);
        EndRowTogglePress(point);
    }

    protected internal override void OnPointerCancel()
    {
        base.OnPointerCancel();
        CancelRowTogglePress();
    }

    internal void BeginRowTogglePress()
    {
        rowPressActive = CanToggleRow;
    }

    internal void EndRowTogglePress(Vector2 point)
    {
        if (!rowPressActive)
            return;

        rowPressActive = false;
        if (CanToggleRow && Bounds.Contains(point))
            flagToggle!.OnClick();
    }

    internal void CancelRowTogglePress()
    {
        rowPressActive = false;
    }

    // The sentence under its name, under the pointer only while it has the rest of its help to say in its tooltip
    private sealed class HelpLabel(SettingRow row) : Label
    {
        protected override bool HitTestVisible => Tooltip.Length > 0;
        protected override long PaintVersion => LabelPaintVersion();

        protected internal override void OnPointerDown(Vector2 point)
        {
            base.OnPointerDown(point);
            row.BeginRowTogglePress();
        }

        protected internal override void OnPointerUp(Vector2 point)
        {
            base.OnPointerUp(point);
            row.EndRowTogglePress(point);
        }

        protected internal override void OnPointerCancel()
        {
            base.OnPointerCancel();
            row.CancelRowTogglePress();
        }
    }

    // The narrow-row note line under the name, forwarding clicks to the row while preserving any hover tooltip
    private sealed class NoteLineLabel(SettingRow row) : Label
    {
        protected override long PaintVersion => LabelPaintVersion();

        protected internal override void OnPointerDown(Vector2 point)
        {
            base.OnPointerDown(point);
            row.BeginRowTogglePress();
        }

        protected internal override void OnPointerUp(Vector2 point)
        {
            base.OnPointerUp(point);
            row.EndRowTogglePress(point);
        }

        protected internal override void OnPointerCancel()
        {
            base.OnPointerCancel();
            row.CancelRowTogglePress();
        }
    }

    // What its sentence shows when nothing found it by the rest, the first sentence of its help
    private readonly string shortHelp = string.Empty;

    /// <summary>
    /// The first sentence of a help text, up to a full stop with a space and a capital letter or a digit after it, all of
    /// it when there's no such stop. A stop inside a name (.editorconfig, 1.5) has no space after it.
    /// </summary>
    internal static string FirstSentence(string said)
    {
        for (int i = 0; i + 2 < said.Length; i++)
        {
            if (said[i] is '.' or '?' or '!' && said[i + 1] == ' ' && (char.IsUpper(said[i + 2]) || char.IsDigit(said[i + 2])))
                return said[..(i + 1)];
        }

        return said;
    }

    // Whether a word of the search is in its key, which shows the key whether it's looked at or not
    private bool KeyLit;

    /// <summary>Whether it's still flashing from being gone to.</summary>
    public bool Flashing => flash > 0.001f;

    /// <summary>Its background flashed in the accent and faded back out, for a row gone to by a link to it.</summary>
    public void Flash()
    {
        flash = 1.0f;
        Tweens.Play(Tween.To(() => flash, value => flash = value, 0.0f, FLASH_TIME).SetEasing(Easing.InQuad), this);
    }

    // The flash put out there and then, for a row being edited. A pair added straight after going to the row was a flood
    // of the accent over the line being typed
    private void StopFlash()
    {
        Tweens.Kill(this);
        flash = 0.0f;
    }

    protected override void Update(float dt)
    {
        // Its key only while it's being looked at (the pointer on it, the keyboard in it) or a search found it there. Down
        // every row of hundreds it was a second name to read past. Its room stays, so the pills and reset don't move
        if (!page.CompactRows)
            key.Opacity = IsHovered || HasHoveredChild() || HasFocus(this) || KeyLit ? KEY_FAINT : 0.0f;

        if (typed is { } text)
        {
            typedFor += dt;
            if (typedFor >= TYPED_AFTER)
            {
                typed = null;
                page.Changed(Setting.Key, new StringValue(text));
            }
        }

        base.Update(dt);
    }

    protected override void Paint(UIDrawList list)
    {
        // always there, see-through when not lit, or the row's title and help shift along a quad as the pointer comes
        // by and get blended with each other between ticks (ToggleButton has why)
        list.RoundRect(Bounds, ROUND, list.Skin.TextColor with { W = IsHovered || HasHoveredChild() ? 0.04f : 0.0f });

        // A soft wash of the accent while the keyboard is somewhere in it, so the row being set stands out as a whole
        // and not only the ring round its control. There and see-through without it for the same reason
        Vector4 accent = list.Skin.AccentColor;
        list.RoundRect(Bounds, ROUND, accent with { W = HasFocus(this) ? FOCUS_WASH : 0.0f });

        // The flash of a row gone to over that, there and see-through the rest of the time for the same reason
        list.RoundRect(Bounds, ROUND, accent with { W = accent.W * FLASH_STRENGTH * flash });

        // A dot of the accent in front of its name while it's changed, in the room the row keeps on its left so marking it
        // moves nothing. It was a line down the row's whole edge, a stripe on one side that read as decoration. Always
        // there and see-through while it's not, the same as the rest
        float dot = 3.0f * page.ZoomNow;
        var at = new Vector2(Bounds.Min.X + indent + 7.0f, name.Bounds.IsEmpty ? Bounds.Max.Y - PAD - dot * 3.0f : name.Bounds.Center.Y);
        list.RoundRect(new UIRect(at - new Vector2(dot, dot), at + new Vector2(dot, dot)), dot, accent with { W = modified ? 1.0f : 0.0f });
        base.Paint(list);
    }

    // Whether whatever has the keyboard is something or in it
    private static bool HasFocus(UIComponent of)
    {
        for (UIComponent? at = of.Module?.Compositor.Focus; at is not null; at = at.Parent)
        {
            if (at == of)
                return true;
        }

        return false;
    }

    // Anything in it under the pointer, however deep, its control is down in the right column
    private bool HasHoveredChild() => Hovered(this);

    private static bool Hovered(UIComponent of)
    {
        // By index, a foreach over the list would make an enumerator every paint
        IReadOnlyList<UIComponent> children = of.Children;
        for (int i = 0; i < children.Count; i++)
        {
            if (children[i].IsHovered || Hovered(children[i]))
                return true;
        }

        return false;
    }
}
