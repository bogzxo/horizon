using System.Numerics;

using Horizon.HIDL.Runtime;
using Horizon.Rendering;
using Horizon.UI.Drawing;

namespace Horizon.UI.Components;

internal sealed partial class SettingRow
{
    private Action<IRuntimeValue?> Cards(UISetting setting, float width)
    {
        string[] choices = setting.Choices ?? [];
        if (choices.Length == 0)
            return _ => { };

        bool compact = setting.ChoiceCardColumns > 0;
        float gap = (compact ? 4.0f : 8.0f) * page.ZoomNow;
        float preferred = (compact ? 63.0f : 108.0f) * page.ZoomNow;
        int maximum = compact ? Math.Min(choices.Length, setting.ChoiceCardColumns) : choices.Length;
        int columns = Math.Clamp((int)((width + gap) / (preferred + gap)), 1, maximum);
        float cardWidth = Math.Max(1.0f, Math.Min((compact ? 96.0f : 160.0f) * page.ZoomNow, (width - (columns - 1) * gap) / columns));
        float previewHeight = page.CardPreviewOf is null ? 0.0f : (compact ? 28.0f : 42.0f) * page.ZoomNow;
        var grid = Add(new GridPanel { Columns = columns, Spacing = gap, Anchor = Origin.Left, Pivot = Origin.Left });
        faded.Add(grid);
        var cards = new ChoiceCard[choices.Length];
        for (int i = 0; i < choices.Length; i++)
        {
            string choice = choices[i];
            cards[i] = grid.Add(new ChoiceCard(this, choice, previewHeight)
            {
                Label = setting.LabelAt(i, choice),
                LabelScale = page.RowBodyScale,
                Align = Origin.Bottom,
                Indicator = UIResize.Bottom,
                Size = new Vector2(cardWidth, page.RowControlHeight + previewHeight),
                Animated = false,
                OnPressed = () => page.Changed(setting.Key, new StringValue(choice))
            });
        }

        var description = Add(new Label
        {
            TextScale = page.RowBodyScale,
            Wrap = true,
            Align = Origin.TopLeft,
            Anchor = Origin.Left,
            Pivot = Origin.Left,
            Size = new Vector2(width, 0.0f)
        });
        faded.Add(description);
        return value =>
        {
            string chosen = value is StringValue text ? text.Value : string.Empty;
            choiceText = setting.LabelOf(chosen);
            choiceHelp = setting.HelpOf(chosen);
            description.Text = UIRichText.Literal(choiceHelp);
            description.Visible = choiceHelp.Length > 0;
            for (int i = 0; i < cards.Length; i++)
            {
                ChoiceCard card = cards[i];
                string? reason = page.ChoiceDisabledReasonOf?.Invoke(setting.Key, choices[i]);
                card.Enabled = reason is null;
                card.Selected = choices[i] == chosen;
                card.Tooltip = reason ?? setting.HelpAt(i);
            }
        };
    }

    private sealed class ChoiceCard(SettingRow row, string choice, float previewHeight) : Button
    {
        protected internal override void OnTextInput(char character)
        {
            if (!row.Offer(this, character))
                base.OnTextInput(character);
        }

        protected override void Paint(UIDrawList list)
        {
            base.Paint(list);
            if (previewHeight <= 0 || row.page.CardPreviewOf is not { } preview)
                return;

            list.BeginPart(3);
            const float inset = 6.0f;
            var area = new UIRect(new Vector2(Bounds.Min.X + inset, Bounds.Max.Y - previewHeight),
                new Vector2(Bounds.Max.X - inset, Bounds.Max.Y - inset));
            if (!area.IsEmpty)
            {
                preview(row.Setting.Key, choice, list, area);
                if (Selected && row.Setting.ChoiceCardColumns > 0)
                {
                    float size = MathF.Min(16.0f, area.Height);
                    UIRect mark = new(area.Max - new Vector2(size), area.Max);
                    list.RoundRect(mark, 2.0f, Vector4.One);
                    list.Symbol("check", mark, list.Skin.TextColor);
                }
            }
        }
    }
}
