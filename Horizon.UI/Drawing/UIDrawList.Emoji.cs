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
    private readonly record struct EmojiGlyph(string? Key, bool Colored);

    private static readonly Lazy<SystemEmojiFont?> emojiFont = new(SystemEmojiFont.LoadDefault);
    private static readonly ConditionalWeakTable<TextureAtlas, ConcurrentDictionary<int, EmojiGlyph>> emojiGlyphs = new();

    private bool DrawEmoji(ReadOnlySpan<char> text, Vector2 pen, float lineHeight, float textScale,
        float boldAdvance, Vector4 color, out int units, out float advance)
    {
        units = 0;
        advance = 0;
        if (!GraphicsDevice.IsAvailable || Rune.DecodeFromUtf16(text, out Rune rune, out units) != System.Buffers.OperationStatus.Done
            || rune.Value is > 0x33ff and < 0x1f000 or > 0x1faff || emojiFont.Value is not { } font)
            return false;

        TextureAtlas atlas = Skin.Atlas;
        var cache = emojiGlyphs.GetOrCreateValue(atlas);
        EmojiGlyph glyph = cache.GetOrAdd(rune.Value, static (scalar, state) =>
        {
            if (state.font.Read(scalar) is not { } bitmap)
                return default;

            string key = $"system-emoji:{scalar:x}";
            var pixels = new SpritePixels(bitmap.Image.Pixels, bitmap.Image.Width, bitmap.Image.Height);
            state.atlas.Request(key, pixels, most: 64);
            return new EmojiGlyph(key, bitmap.Colored);
        }, (font, atlas));
        if (glyph.Key is null)
            return false;

        // Keep the code editor's existing UTF-16 advances for caret placement, hit testing, and wrapping.
        for (int i = 0; i < units; i++)
            advance += Font.AdvanceOf(text[i]) * textScale + boldAdvance;

        if (!atlas.TryGet(glyph.Key, out var region))
        {
            Uncacheable();
            return atlas.HasPending;
        }

        float fit = MathF.Min(advance / region.Size.X, lineHeight / region.Size.Y) * 0.9f;
        Vector2 size = region.Size * fit;
        Vector2 center = pen + new Vector2(advance, -lineHeight) * 0.5f;
        var bounds = new UIRect(center - size * 0.5f, center + size * 0.5f);
        Vector4 tint = glyph.Colored ? new Vector4(1, 1, 1, color.W) : color;
        Quad(bounds, region.Position, region.Position + region.Size, SpriteItem.PackColor(tint), ATLAS_SLOT);
        return true;
    }
}
