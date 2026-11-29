// The one quad everything that is drawn as instances of a quad is drawn with, the sprites, the shapes and the
// tiles. A square of one by one around the origin (-0.5 to 0.5) with the texture coordinates of an image that has
// its first row at the top, two triangles, six vertices. It has no vertex buffer at all, the corners come out of
// the vertex number, so a draw of it is DrawInstanced(Triangles, 6, count) and nothing else has to be bound.

static const float2 QUAD_POSITIONS[4] = { float2(-0.5, -0.5), float2(0.5, -0.5), float2(0.5, 0.5), float2(-0.5, 0.5) };
static const float2 QUAD_TEXCOORDS[4] = { float2(0.0, 1.0), float2(1.0, 1.0), float2(1.0, 0.0), float2(0.0, 0.0) };

// Which corner of the quad a vertex of the draw is (indexed via the shared 0,1,2,0,2,3 quad index buffer).
uint quadCorner(uint vertexId)
{
    return vertexId & 3u;
}

// The instance the draw is on, counted from the first instance of the frame's buffer rather than of the draw.
uint quadInstance(uint instanceId, uint baseInstance)
{
    return instanceId + baseInstance;
}

// A colour packed into a uint, red in the low byte, back to 0 to 1.
float4 unpackColor(uint packed)
{
    return float4(packed & 0xFFu, (packed >> 8) & 0xFFu, (packed >> 16) & 0xFFu, packed >> 24) / 255.0;
}

// HDR emissive RGB gain buckets encoded in SpriteItem.Flags bits 29..31 (0 = bit-identical SDR 1.0 fast path).
// Must match SpriteItem.HdrGainShift / HdrGainMask / HdrGains in SpriteItem.cs.
static const uint HDR_GAIN_SHIFT = 29u;
static const uint HDR_GAIN_MASK = 0xE0000000u;
static const float HDR_GAINS[8] = { 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 10.0, 16.0 };

float4 unpackColorHdr(uint packed, uint flags)
{
    float4 c = unpackColor(packed);
    uint code = flags >> HDR_GAIN_SHIFT;
    if (code != 0u)
        c.rgb *= HDR_GAINS[code];
    return c;
}
