using System.Numerics;

using Horizon.Core;
using Horizon.Core.Components;

namespace Horizon.Rendering.Text;

/// <summary>Horizontal alignment for world-space <see cref="Text2DComponent"/>.</summary>
public enum Text2DAlignment
{
    Left,
    Center,
    Right
}

/// <summary>
/// World-space 2D text component for in-world labels, damage numbers, signs, and HUD overlays
/// anchored directly to an entity's <see cref="TransformComponent2D"/>.
/// </summary>
public sealed class Text2DComponent : GameComponent
{
    public override ComponentCapabilities Capabilities => ComponentCapabilities.None;

    [Inspect]
    public string Text { get; set; } = string.Empty;

    [Inspect]
    public string FontPath { get; set; } = string.Empty;

    [Inspect(0.05f, 16.0f)]
    public float Scale { get; set; } = 1.0f;

    [Inspect(Color = true)]
    public Vector4 Color { get; set; } = Vector4.One;

    [Inspect]
    public Text2DAlignment Alignment { get; set; } = Text2DAlignment.Center;

    [Inspect]
    public int SortingLayer { get; set; }

    [Inspect]
    public int OrderInLayer { get; set; }

    [Inspect]
    public Vector2 Offset { get; set; }

    /// <summary>Resolved world-space anchor position for rendering this text.</summary>
    public Vector2 WorldAnchor =>
        Parent is not null && Parent.TryGetComponent(out TransformComponent2D t)
            ? t.TransformPoint(Offset)
            : Offset;
}
