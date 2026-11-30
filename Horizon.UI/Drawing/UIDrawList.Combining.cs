using System.Buffers;
using System.Collections.Concurrent;
using System.Numerics;
using System.Runtime.CompilerServices;
using System.Text;

using Horizon.Graphics;
using Horizon.Rendering.Spriting;
using Horizon.Rendering.Text;

namespace Horizon.UI.Drawing;

public sealed partial class UIDrawList
{
    private const float MarkRasterHeight = 64f;
    private readonly record struct MarkImage(string? Key, GlyphBox Box);
    private enum MarkSide : byte { Through, Above, Below }
    private readonly record struct MarkPlacement(AtlasRegion Region, float Top, MarkSide Side);

    private static readonly ConditionalWeakTable<TextureAtlas, ConcurrentDictionary<(int, int), MarkImage>> markImages = new();

    private void DrawCombiningMarks(ReadOnlySpan<char> element, UIFont font, CharDefinition baseGlyph, Vector2 pen, float scale, float advance, uint packed)
    {
        if (!GraphicsDevice.IsAvailable || advance <= 0 || font.LineHeight <= 0)
            return;
        if ((font.Outlines ?? Skin.Font.Outlines) is not { } outlines)
            return;

        // The first scalar was already drawn as the base. Every mark is centered in the same cell.
        ReadOnlySpan<char> tail = element[(element.Length > 1 && char.IsSurrogatePair(element[0], element[1]) ? 2 : 1)..];
        MarkPlacement[]? rented = null;
        Span<MarkPlacement> placed = tail.Length <= 12 ? stackalloc MarkPlacement[12] : rented = ArrayPool<MarkPlacement>.Shared.Rent(tail.Length);
        try
        {
            TextureAtlas atlas = Skin.Atlas;
            var cache = markImages.GetOrCreateValue(atlas);
            GlyphOutlines? fallback = Skin.Font.Outlines;
            float rasterScale = MarkRasterHeight / font.LineHeight;
            float ascent = font.Baseline * rasterScale, descent = ascent - MarkRasterHeight;
            bool baseHasInk = baseGlyph.Size.Y > 0;
            // Field glyphs include the distance-field padding. Place marks outside the ink itself.
            float baseTop = (font.Baseline - baseGlyph.Offset.Y - font.Field.Spread) * rasterScale;
            float baseBottom = (font.Baseline - baseGlyph.Offset.Y - baseGlyph.Size.Y + font.Field.Spread) * rasterScale;
            float upper = float.NegativeInfinity, lower = float.PositiveInfinity;
            float upperStart = upper, lowerStart = lower;
            int count = 0;
            foreach (Rune rune in tail.EnumerateRunes())
            {
                if (!CodeTextClusters.IsMark(rune))
                    continue;
                MarkImage glyph = MarkOf(cache, atlas, outlines, rune.Value);
                if (glyph.Key is null && fallback is not null && fallback != outlines)
                    glyph = MarkOf(cache, atlas, fallback, rune.Value);
                if (glyph.Key is null)
                    continue;
                if (!atlas.TryGet(glyph.Key, out AtlasRegion region))
                {
                    Uncacheable();
                    continue;
                }

                float top = -glyph.Box.Top, height = glyph.Box.Height;
                MarkSide side = MarkSide.Through;
                if (top - height > MarkRasterHeight * 0.27f)
                {
                    side = MarkSide.Above;
                    if (float.IsNegativeInfinity(upper))
                    {
                        if (baseHasInk)
                            top = MathF.Max(top, MathF.Min(baseTop + 1, ascent - height * 0.4f) + height);
                        upperStart = top - height;
                    }
                    else
                        top = MathF.Max(top, upper + height + 2);
                    upper = top;
                }
                else if (top <= 0)
                {
                    side = MarkSide.Below;
                    if (float.IsPositiveInfinity(lower))
                    {
                        if (baseHasInk)
                            top = MathF.Min(top, MathF.Max(baseBottom - 1, descent + height * 0.4f));
                        lowerStart = top;
                    }
                    else
                        top = MathF.Min(top, lower - 2);
                    lower = top - height;
                }
                placed[count++] = new MarkPlacement(region, top, side);
            }

            float factor = scale / rasterScale;
            float aboveFit = upper > ascent ? Math.Clamp((ascent - upperStart) / (upper - upperStart), 0.1f, 1f) : 1f;
            float belowFit = lower < descent ? Math.Clamp((lowerStart - descent) / (lowerStart - lower), 0.1f, 1f) : 1f;
            float baseline = pen.Y - font.Baseline * scale;
            foreach (MarkPlacement mark in placed[..count])
            {
                float top = mark.Top, height = mark.Region.Size.Y;
                if (mark.Side == MarkSide.Above)
                {
                    top = MathF.Min(ascent, upperStart + (top - upperStart) * aboveFit);
                    height *= aboveFit;
                }
                else if (mark.Side == MarkSide.Below)
                {
                    top = MathF.Max(descent + height * belowFit, lowerStart + (top - lowerStart) * belowFit);
                    height *= belowFit;
                }
                float width = MathF.Min(advance, mark.Region.Size.X * factor);
                float left = pen.X + (advance - width) * 0.5f;
                float y = baseline + top * factor;
                var box = new UIRect(new Vector2(left, y - height * factor), new Vector2(left + width, y));
                Quad(box, mark.Region.Position, mark.Region.Position + mark.Region.Size, packed, ATLAS_SLOT);
            }
        }
        finally
        {
            if (rented is not null)
                ArrayPool<MarkPlacement>.Shared.Return(rented);
        }
    }

    private static MarkImage MarkOf(ConcurrentDictionary<(int, int), MarkImage> cache, TextureAtlas atlas, GlyphOutlines outlines, int codepoint) =>
        cache.GetOrAdd((outlines.Id, codepoint), static (key, state) => MakeMark(state.atlas, state.outlines, key.Item2), (atlas, outlines));

    private static MarkImage MakeMark(TextureAtlas atlas, GlyphOutlines outlines, int codepoint)
    {
        byte[] mask = [];
        if (!outlines.RasterizeMark(codepoint, MarkRasterHeight, ref mask, out GlyphBox box) || box.IsEmpty)
            return default;

        byte[] rgba = new byte[box.Width * box.Height * 4];
        for (int at = 0; at < rgba.Length; at += 4)
        {
            rgba[at] = rgba[at + 1] = rgba[at + 2] = 255;
            rgba[at + 3] = mask[at / 4];
        }
        string key = $"combining-mark:{outlines.Id}:{codepoint}";
        atlas.Request(key, new SpritePixels(rgba, box.Width, box.Height), most: 0);
        return new MarkImage(key, box);
    }
}
