using System.Globalization;
using System.Numerics;

using Horizon.HIDL.Runtime;

namespace Horizon.UI.Components;

/// <summary>
/// A text box for a number. Whatever is typed is read as one as it is typed, and while the box doesn't have the
/// focus it shows the number it holds, however it was written. Dragging across it changes the number without
/// the keyboard.
/// </summary>
public class NumberBox : TextBox
{
    private const string DECIMAL_DIGITS = "0123456789.,-";
    private const string INTEGER_DIGITS = "0123456789-";

    private IRuntimeValue? changedHandler;
    private float number;
    private float dragFrom;
    private float dragStart;
    private bool dragged;
    private bool allowDecimals = true;
    private int precision = 6;

    // The number as it was last written out, so a box at rest doesn't write it again every tick (a string a tick, a
    // window full of properties made kilobytes of them)
    private string? shown;
    private float shownFor;

    /// <summary>Whether decimal separators (<c>.</c> and <c>,</c>) are accepted and preserved as floats.</summary>
    public bool AllowDecimals
    {
        get => allowDecimals;
        set
        {
            if (allowDecimals == value)
                return;

            allowDecimals = value;
            AllowedCharacters = value ? DECIMAL_DIGITS : INTEGER_DIGITS;
            if (!value)
            {
                number = MathF.Round(number);
                if (!IsFocused)
                    Text = Format(number);
            }
        }
    }

    /// <summary>Convenience inverse of <see cref="AllowDecimals"/> for whole-number inputs.</summary>
    public bool IsInteger
    {
        get => !allowDecimals;
        set => AllowDecimals = !value;
    }

    /// <summary>Optional step increment applied during drag/step rounding (0 disables stepping).</summary>
    public float Step { get; set; }

    /// <summary>Maximum fractional decimal places displayed when formatted (0–7, default 6).</summary>
    public int Precision
    {
        get => precision;
        set => precision = Math.Clamp(value, 0, 7);
    }

    /// <summary>The number in the box.</summary>
    public float Value
    {
        get => number;
        set
        {
            float sanitized = allowDecimals ? value : MathF.Round(value);
            number = sanitized;
            empty = false;

            // What somebody is in the middle of typing is theirs, "1." mustn't turn back into "1" under their fingers.
            if (!IsFocused)
            {
                shown = Format(sanitized);
                shownFor = sanitized;
                Text = shown;
            }
        }
    }

    /// <summary>
    /// Whether it shows no number at all, its placeholder instead, until one is typed or set. For a number that isn't
    /// set and has nothing to stand in for it (a form's field that whoever reads it works out).
    /// </summary>
    public bool Empty
    {
        get => empty;
        set
        {
            empty = value;
            if (empty && !IsFocused)
                Text = string.Empty;
        }
    }

    private bool empty;

    /// <summary>How much a unit of dragging across the box changes the number by.</summary>
    public float DragStep { get; set; } = 1.0f;

    /// <summary>Called with the new number whenever typing, blurring/committing, or dragging changes it.</summary>
    public Action<float>? OnValueChanged { get; set; }

    public NumberBox()
    {
        AllowedCharacters = DECIMAL_DIGITS;
        MaxLength = 24;
        Text = "0";
        shown = "0";
        shownFor = 0.0f;
    }

    public NumberBox(float value)
        : this()
    {
        Value = value;
    }

    /// <summary>Parses a numeric string using invariant culture (normalizing <c>,</c> as a decimal point when <see cref="AllowDecimals"/> is true).</summary>
    public bool TryParseValue(string? raw, out float result)
    {
        result = 0.0f;
        if (string.IsNullOrWhiteSpace(raw))
            return false;

        string cleaned = raw.Trim();
        if (allowDecimals)
        {
            if (cleaned.Contains(',') && !cleaned.Contains('.'))
                cleaned = cleaned.Replace(',', '.');
            else if (cleaned.Contains(',') && cleaned.Contains('.'))
                cleaned = cleaned.Replace(",", string.Empty, StringComparison.Ordinal);
        }
        else if (cleaned.Contains(',') && !cleaned.Contains('.'))
        {
            cleaned = cleaned.Replace(',', '.');
        }

        if (!float.TryParse(cleaned, NumberStyles.Float, CultureInfo.InvariantCulture, out float parsed) || !float.IsFinite(parsed))
            return false;

        result = allowDecimals ? parsed : MathF.Round(parsed);
        return true;
    }

    /// <summary>Parses <paramref name="raw"/> or returns <paramref name="fallback"/> if incomplete or invalid.</summary>
    public float ParseValue(string? raw, float fallback = 0.0f) =>
        TryParseValue(raw, out float parsed) ? parsed : fallback;

    /// <summary>Commits the current <see cref="TextBox.Text"/> into <see cref="Value"/>, formatting cleanly without truncating decimals.</summary>
    public bool Commit()
    {
        if (TryParseValue(Text, out float parsed))
        {
            Report(parsed);
            shown = Format(number);
            shownFor = number;
            if (Text != shown)
                Text = shown;
            return true;
        }

        if (empty)
        {
            if (Text.Length > 0)
                Text = string.Empty;
        }
        else
        {
            shown = Format(number);
            shownFor = number;
            if (Text != shown)
                Text = shown;
        }
        return false;
    }

    public override void OnFocusLost()
    {
        Commit();
        base.OnFocusLost();
    }

    protected internal override void OnTextInput(char character)
    {
        if (character == UIKeyboard.ENTER && TakeKey?.Invoke(character) != true)
        {
            Commit();
            Submit();
            return;
        }

        base.OnTextInput(character);
    }

    protected override void TextChanged()
    {
        // Half a number ("-", "1.") isn't complete yet, Wait until valid digits finish typing or Commit() runs on blur.
        if (Text.EndsWith('.') || Text.EndsWith(','))
            return;

        if (!TryParseValue(Text, out float typed))
            return;

        Report(typed);
    }

    protected internal override void OnPointerDown(Vector2 point)
    {
        base.OnPointerDown(point);

        dragFrom = point.X;
        dragStart = number;
        dragged = false;
    }

    protected internal override void OnPointerDrag(Vector2 point)
    {
        float distance = point.X - dragFrom;

        // A little slack, or every click would nudge the number.
        if (!dragged && MathF.Abs(distance) < 4.0f)
            return;

        dragged = true;

        float step = !allowDecimals ? MathF.Max(1.0f, Step > 0.0f ? MathF.Round(Step) : 1.0f) : Step;
        float moved = dragStart + distance * DragStep * 0.25f;
        moved = step > 0.0f
            ? MathF.Round(moved / step, MidpointRounding.AwayFromZero) * step
            : MathF.Round(moved, 3);
        if (!allowDecimals)
            moved = MathF.Round(moved);

        if (moved == number)
            return;

        Text = Format(moved);
        Report(moved);
    }

    protected override void Update(float dt)
    {
        base.Update(dt);

        // Tidied up once whoever was typing has left, "007" and "" both stand for a number.
        if (IsFocused || IsPressed)
            return;

        if (empty)
        {
            if (Text.Length > 0)
                Text = string.Empty;
            return;
        }

        if (shown is null || !shownFor.Equals(number))
        {
            shown = Format(number);
            shownFor = number;
        }

        if (Text != shown)
            Text = shown;
    }

    private void Report(float value)
    {
        float normalized = allowDecimals ? value : MathF.Round(value);
        if (normalized == number && !empty)
            return;

        number = normalized;
        empty = false;
        OnValueChanged?.Invoke(normalized);
        InvokeScript(changedHandler, new NumberValue(normalized));
    }

    private string Format(float value)
    {
        if (!allowDecimals || precision <= 0)
            return MathF.Round(value).ToString("0", CultureInfo.InvariantCulture);

        string fmt = precision switch
        {
            1 => "0.#",
            2 => "0.##",
            3 => "0.###",
            4 => "0.####",
            5 => "0.#####",
            7 => "0.#######",
            _ => "0.######"
        };
        return value.ToString(fmt, CultureInfo.InvariantCulture);
    }

    protected override void DefineScript()
    {
        base.DefineScript();

        Expose("value", () => Value, value => Value = value);
        Expose("drag_step", () => DragStep, value => DragStep = value);
        Expose("step", () => Step, value => Step = value);
        Expose("allow_decimals", () => AllowDecimals, value => AllowDecimals = value);
        Expose("is_integer", () => IsInteger, value => IsInteger = value);
        Expose("on_value_changed", () => changedHandler ?? new NullValue(), value => changedHandler = value);
    }
}
