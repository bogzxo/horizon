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
    private readonly record struct EmojiGlyph(string? Key, bool Colored);

    private static readonly Lazy<SystemEmojiFont?> emojiFont = new(SystemEmojiFont.LoadDefault);
    private static readonly ConditionalWeakTable<TextureAtlas, EmojiSizes> emojiGlyphs = new();

    private sealed class EmojiSizes
    {
        internal readonly ConcurrentDictionary<string, EmojiGlyph> Small = new(StringComparer.Ordinal);
        internal readonly ConcurrentDictionary<string, EmojiGlyph> Medium = new(StringComparer.Ordinal);
        internal readonly ConcurrentDictionary<string, EmojiGlyph> Large = new(StringComparer.Ordinal);
    }

    private void DrawEmoji(ReadOnlySpan<char> element, Vector2 pen, float lineHeight, float advance, Vector4 color)
    {
        Vector2 center = pen + new Vector2(advance, -lineHeight) * 0.5f;
        float height = MathF.Min(advance, lineHeight) * 0.85f;
        if (height <= 0)
            return;

        EmojiGlyph glyph = default;
        TextureAtlas atlas = Skin.Atlas;
        if (GraphicsDevice.IsAvailable && element.Length <= 128)
        {
            EmojiSizes sizes = emojiGlyphs.GetValue(atlas, static _ => new EmojiSizes());
            float pixels = height * scale.X;
            int rasterSize = pixels <= 32 ? 32 : pixels <= 64 ? 64 : 128;
            var cache = rasterSize == 32 ? sizes.Small : rasterSize == 64 ? sizes.Medium : sizes.Large;
            if (!cache.GetAlternateLookup<ReadOnlySpan<char>>().TryGetValue(element, out glyph))
                glyph = cache.GetOrAdd(element.ToString(), static (cluster, state) => MakeEmoji(state.atlas, cluster, state.rasterSize), (atlas, rasterSize));
        }

        if (glyph.Key is { } key && atlas.TryGet(key, out var region))
        {
            float fit = height / MathF.Max(region.Size.X, region.Size.Y);
            Vector2 half = region.Size * fit * 0.5f;
            Vector4 tint = glyph.Colored ? new Vector4(1, 1, 1, color.W) : color;
            Quad(new UIRect(center - half, center + half), region.Position, region.Position + region.Size, SpriteItem.PackColor(tint), ATLAS_SLOT);
            return;
        }

        // An unavailable sequence occupies the same box as its raster would.
        if (glyph.Key is not null)
            Uncacheable();
        Vector2 box = new(height * 0.33f, height * 0.43f);
        RoundOutline(new UIRect(center - box, center + box), 1.0f, 1.0f, color);
    }

    private static EmojiGlyph MakeEmoji(TextureAtlas atlas, string cluster, int size)
    {
        SystemEmojiFont.Bitmap? bitmap = MacEmojiRasterizer.Read(cluster, size) is { } shaped
            ? new(shaped, Colored: true)
            : SingleEmoji(cluster);
        if (bitmap is not { } ready)
            return default;

        string key = $"system-emoji:{size}:{cluster}";
        atlas.Request(key, new SpritePixels(ready.Image.Pixels, ready.Image.Width, ready.Image.Height), most: size);
        return new EmojiGlyph(key, ready.Colored);
    }

    private static SystemEmojiFont.Bitmap? SingleEmoji(string cluster)
    {
        if (Rune.DecodeFromUtf16(cluster, out Rune scalar, out int units) != OperationStatus.Done)
            return null;
        if (units != cluster.Length && (units + 1 != cluster.Length || cluster[units] != '\ufe0f'))
            return null;
        return emojiFont.Value?.Read(scalar.Value);
    }
}
