using System.Numerics;

using Horizon.Rendering;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>
/// Standard centred empty-state view consisting of an optional Codicon, title, descriptive body, and optional primary
/// action button. All typography and colours resolve through <see cref="UIInkRole"/> and <see cref="UISkinTokens"/>.
/// </summary>
public class EmptyState : StackPanel
{
    private readonly Label iconLabel;
    private readonly Label titleLabel;
    private readonly Label bodyLabel;
    private readonly Button actionButton;

    public string Icon
    {
        get => iconName;
        set
        {
            iconName = value ?? string.Empty;
            iconLabel.Visible = iconName.Length > 0;
            iconLabel.Text = iconName.Length > 0 ? $"$({iconName})" : string.Empty;
        }
    }

    public string Title
    {
        get => titleLabel.Text;
        set
        {
            titleLabel.Text = value ?? string.Empty;
            titleLabel.Visible = titleLabel.Text.Length > 0;
        }
    }

    public string Body
    {
        get => bodyLabel.Text;
        set
        {
            bodyLabel.Text = value ?? string.Empty;
            bodyLabel.Visible = bodyLabel.Text.Length > 0;
        }
    }

    public string ActionLabel
    {
        get => actionButton.Label;
        set
        {
            actionButton.Label = value ?? string.Empty;
            actionButton.Visible = actionButton.Label.Length > 0 && actionButton.OnPressed is not null;
        }
    }

    public Action? OnAction
    {
        get => actionButton.OnPressed;
        set
        {
            actionButton.OnPressed = value;
            actionButton.Visible = actionButton.Label.Length > 0 && value is not null;
        }
    }

    private string iconName = string.Empty;

    public EmptyState(string icon = "", string title = "", string body = "", string? actionLabel = null, Action? onAction = null)
    {
        Direction = UIDirection.Vertical;
        Fill = UIFill.Horizontal;
        Spacing = 8.0f;
        Padding = new UIEdges(12.0f, 32.0f, 12.0f, 12.0f);

        iconLabel = Add(new Label
        {
            TextScale = 0.34f,
            InkRole = UIInkRole.Muted,
            Anchor = Origin.Center,
            Pivot = Origin.Center,
            Align = Origin.Center,
            Visible = false
        });

        titleLabel = Add(new Label
        {
            TextScale = 0.145f,
            Bold = true,
            InkRole = UIInkRole.Secondary,
            Anchor = Origin.Center,
            Pivot = Origin.Center,
            Align = Origin.Center,
            Wrap = true,
            Visible = false
        });

        bodyLabel = Add(new Label
        {
            TextScale = 0.125f,
            InkRole = UIInkRole.Muted,
            Anchor = Origin.Center,
            Pivot = Origin.Center,
            Align = Origin.Center,
            Wrap = true,
            Visible = false
        });

        actionButton = Add(new Button
        {
            Style = "button_flat",
            LabelScale = 0.125f,
            Animated = false,
            Anchor = Origin.Center,
            Pivot = Origin.Center,
            Visible = false
        });

        Icon = icon;
        Title = title;
        Body = body;
        OnAction = onAction;
        if (!string.IsNullOrEmpty(actionLabel))
            ActionLabel = actionLabel;
    }
}
