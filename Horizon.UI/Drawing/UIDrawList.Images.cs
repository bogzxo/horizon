using System.Numerics;

using Horizon.Graphics;
using Horizon.Rendering.Spriting;

namespace Horizon.UI.Drawing;

public sealed partial class UIDrawList
{
    /// <summary>Draws a whole texture rotated around its center, clipped to the viewport and inherited clips.</summary>
    /// <param name="texture">The source image.</param>
    /// <param name="rect">The image's unrotated rectangle at its displayed size.</param>
    /// <param name="radians">The rotation in layout coordinates.</param>
    /// <param name="tint">The tint multiplied into the image.</param>
    public void RotatedImage(Texture texture, UIRect rect, float radians, Vector4 tint)
    {
        if (radians == 0.0f)
        {
            Image(texture, rect, tint);
            return;
        }

        if (rect.IsEmpty)
            return;

        var (sin, cos) = MathF.SinCos(radians);
        Vector2 fit = new(MathF.Abs(cos) * rect.Width + MathF.Abs(sin) * rect.Height,
            MathF.Abs(sin) * rect.Width + MathF.Abs(cos) * rect.Height);
        Vector2 halfTexels = fit / rect.Size * new Vector2(texture.Width, texture.Height) * 0.5f;

        // Atlas and image UVs are normally upright. The UI shader uses the sprite-only flash bit to
        // unrotate these centered texel offsets, so both snapshot paths can clip the bounding quad normally.
        Quad(UIRect.FromCenter(rect.Center, fit), -halfTexels, halfTexels,
            SpriteItem.PackColor(tint), ImageSlot(texture) | SpriteItem.FlashFlag, radians, 0.0f, 0.0f, pixelArt: false);
    }
}
