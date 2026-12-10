// The UI's own shader, what UIRenderer draws with. The sprite renderer's quads (see spritebatch/sprites.slang, the
// item is the same 64 bytes) without what only lit sprites want, flashes, lamps and shadows cast, and with shapes of
// its own. A rounded box, the edge of one and the soft shadow under one are a quad each here, worked out from how far
// the pixel is from the shape's edge, where on the sprite renderer a box was seven quads and its edge eight. A shape
// is clipped here as well, a quad cut down on the CPU would have cut its corners off with it. It passes along no more
// from a vertex than the sprites do, with a shape field passing it along for every glyph made the GPU's half of the
// UI four tenths dearer

#include <common/camera.slang>
#include <common/gbuffer.slang>
#include <common/quad.slang>

struct Params
{
    // What the whole batch is moved by
    float4x4 uModel;
};

BIND_UNIFORM(1) ConstantBuffer<Params> params;

// Must match SpriteItem.cs. A shape (SHAPE_FLAG) has its own use for some of it, see below
struct SpriteItem
{
    float2 origin;
    float2 axisX;
    float2 axisY;
    float2 texMin;
    float2 texMax;
    float2 padding;
    uint color;
    uint flags;
    float depth;
    float ring;
};

BIND_BUFFER(3) StructuredBuffer<SpriteItem> items;

BINDLESS_TEXTURES(uTextures);

// Must match SpriteItem.cs. The texture is the low sixteen bits of the flags, its slot in the bindless table.
static const uint TEXTURE_MASK = 0xFFFFu;
static const uint COVERAGE_FLAG = 0x10000u;
static const uint SMOOTH_FLAG = 0x20000u;
static const uint CORNER_FLAG = 0x40000u;
// The sprite batch uses this bit for flashes. In UI draws it marks a rotated image.
static const uint ROTATED_IMAGE_FLAG = 0x80000u;
static const uint FIELD_FLAG = 0x200000u;
static const uint BOLD_FLAG = 0x800000u;

// A rounded box, the edge of one or the shadow of one, worked out per pixel. Its ring is the radius of its corners in
// pixels (for a shadow how far it fades), texMin.x how thick its edge is (0 for a box filled in), texMin.y 1 for a
// shadow, and padding and texMax the clip, its bottom left and top right corner on the screen. Must match UIDrawList.
// Clipped by moving its corners in to the clip, the way the CPU trims a quad, while how far a pixel is from its edge
// is still measured from the middle of the whole of it
static const uint SHAPE_FLAG = 0x2000000u;

// A letter made at the size it's drawn, red is how much of the pixel its ink covers. Must match SpriteItem.cs
static const uint GLYPH_FLAG = 0x4000000u;

// The two halves of a subpixel letter, its texture a coverage for each of red, green and blue. The first is drawn with a
// blend that takes what's there times one less what comes out, so it puts out the coverage, the second with one that
// adds, so it puts out the colour by as much. Together a blend with a weight per channel. Must match SpriteItem.cs
static const uint SUBPIXEL_ERASE_FLAG = 0x8000000u;
static const uint SUBPIXEL_INK_FLAG = 0x10000000u;

// How a letter's coverage is turned into how much of its colour goes over what's under it. Blended as sRGB numbers a
// light letter on a dark ground comes out thinner than its ink and a dark one on a light ground heavier, so the edge is
// lifted a little (DirectWrite's enhanced contrast) and bent by a gamma that goes from heavier for light colours to
// lighter for dark ones
static const float GLYPH_CONTRAST = 0.5;
static const float GLYPH_GAMMA_DARK = 1.15;
static const float GLYPH_GAMMA_LIGHT = 0.8;

// Approximate saturate(lifted)^gamma for gamma in [0.80, 1.15] via q = sqrt(sqrt(x)) without transcendental pow() calls (max error < 0.1/255).
float glyphGammaCurve(float x, float gamma)
{
    float q = sqrt(sqrt(x));
    float om = 1.0 - q;
    float d = gamma - 1.0;
    float f1 = om * (((-1.517853 * q - 3.101536) * q + 0.685517) * q - 0.070777) * q;
    float f2 = om * (((-8.480083 * q + 8.826777) * q - 0.337532) * q - 0.016811) * q;
    float f3 = om * (((-7.657008 * q + 17.694711) * q - 11.206025) * q + 1.248355) * q;
    return saturate(x + d * (f1 + d * (f2 + d * f3)));
}

float3 glyphGammaCurve3(float3 x, float gamma)
{
    float3 q = sqrt(sqrt(x));
    float3 om = 1.0 - q;
    float d = gamma - 1.0;
    float3 f1 = om * (((-1.517853 * q - 3.101536) * q + 0.685517) * q - 0.070777) * q;
    float3 f2 = om * (((-8.480083 * q + 8.826777) * q - 0.337532) * q - 0.016811) * q;
    float3 f3 = om * (((-7.657008 * q + 17.694711) * q - 11.206025) * q + 1.248355) * q;
    return saturate(x + d * (f1 + d * (f2 + d * f3)));
}

float glyphInk(float coverage, float gamma)
{
    float lifted = saturate(coverage * (GLYPH_CONTRAST + 1.0) / (coverage * GLYPH_CONTRAST + 1.0));
    return glyphGammaCurve(lifted, gamma);
}

float3 glyphInk3(float3 coverage, float gamma)
{
    float3 lifted = saturate(coverage * (GLYPH_CONTRAST + 1.0) / (coverage * GLYPH_CONTRAST + 1.0));
    return glyphGammaCurve3(lifted, gamma);
}

// How far out into the field the edge of a bold glyph is, as a share of the field's value at the edge. Must match
// UIFont.BOLD_GROWTH, which widens every bold letter by as much as the ink grows
static const float BOLD_GROWTH = 0.2;

// As much as the sprites pass along and no more, a shape puts its own in what it has no texture for. Its texel is
// where the pixel is from its middle and its texel size how big half of it is, both in pixels, and shape its edge's
// thickness and whether it's a shadow
struct Varyings
{
    float4 position : SV_Position;
    float2 texel : TEXEL;
    float4 color : COLOR;
    nointerpolation uint flags : FLAGS;
    nointerpolation float ring : RING;
    nointerpolation float2 texelSize : TEXELSIZE;
    nointerpolation float2 shape : SHAPE;
};

[shader("vertex")]
Varyings vsMain(uint vertexId : SV_VertexID, uint instanceId : SV_InstanceID, uint baseInstance : SV_StartInstanceLocation)
{
    SpriteItem item = items[quadInstance(instanceId, baseInstance)];
    uint cornerIndex = quadCorner(vertexId);

    // The quad goes from -0.5 to 0.5, the item is described from its bottom left corner
    float2 corner = QUAD_POSITIONS[cornerIndex] + 0.5;

    Varyings output;
    output.texel = lerp(item.texMin, item.texMax, float2(corner.x, 1.0 - corner.y));
    output.color = unpackColorHdr(item.color, item.flags);
    output.flags = item.flags;
    output.ring = item.ring;

    uint texture = item.flags & TEXTURE_MASK;
    output.texelSize = float2(0.0, 0.0);
    if (texture != NO_TEXTURE)
    {
        uint width, height;
        uTextures[NonUniformResourceIndex(texture)].GetDimensions(width, height);
        float2 size = float2(max(width, 1u), max(height, 1u));
        output.texelSize = 1.0 / size;
        if ((item.flags & ROTATED_IMAGE_FLAG) != 0u)
        {
            float sine, cosine;
            sincos(item.ring, sine, cosine);
            float2 point = output.texel;
            // Texture Y increases downwards. Undo the layout rotation in this coordinate space.
            output.texel = float2(cosine * point.x - sine * point.y, sine * point.x + cosine * point.y) + size * 0.5;
        }
    }

    float2 at = item.origin + item.axisX * corner.x + item.axisY * corner.y;
    output.shape = float2(0.0, 0.0);
    if ((item.flags & SHAPE_FLAG) != 0u)
    {
        // Upright always, a shape is never turned. A corner past the clip is moved in to it, all of it out of the
        // clip comes to nothing
        float2 middle = item.origin + (item.axisX + item.axisY) * 0.5;
        at = clamp(at, item.padding, item.texMax);
        output.texel = at - middle;
        output.texelSize = float2(length(item.axisX), length(item.axisY)) * 0.5;
        output.shape = item.texMin;
    }
    else if ((item.flags & (GLYPH_FLAG | FIELD_FLAG | SUBPIXEL_ERASE_FLAG | SUBPIXEL_INK_FLAG)) != 0u)
    {
        // Compute glyph gamma once per vertex rather than per pixel/channel in fsMain (shape is unused on glyph quads).
        float light = saturate(dot(output.color.rgb, float3(0.2126, 0.7152, 0.0722)));
        output.shape.x = lerp(GLYPH_GAMMA_DARK, GLYPH_GAMMA_LIGHT, light);
    }

    float4 world = mul(float4(at, item.depth, 1.0), params.uModel);
    output.position = toClip(world);
    return output;
}

// See sprites.slang, the pixel art filter
float4 smoothTexel(Sampler2D tex, float2 at, float2 box)
{
    float2 corner = at - 0.5 * box;
    float2 blend = clamp((frac(corner) - (1.0 - box)) / box, 0.0, 1.0);

    uint width, height;
    tex.GetDimensions(width, height);
    int2 first = int2(floor(corner));
    int2 last = int2(width, height) - 1;

    float4 a = tex.Load(int3(clamp(first, int2(0, 0), last), 0));
    float4 b = tex.Load(int3(clamp(first + int2(1, 0), int2(0, 0), last), 0));
    float4 c = tex.Load(int3(clamp(first + int2(0, 1), int2(0, 0), last), 0));
    float4 d = tex.Load(int3(clamp(first + int2(1, 1), int2(0, 0), last), 0));

    a.rgb *= a.a;
    b.rgb *= b.a;
    c.rgb *= c.a;
    d.rgb *= d.a;

    float4 result = lerp(lerp(a, b, blend.x), lerp(c, d, blend.x), blend.y);
    if (result.a > 0.0) result.rgb /= result.a;
    return result;
}

// How far a point is outside a box with rounded corners (less than 0 inside it), the box half as big as half either way
float roundBox(float2 p, float2 half, float radius)
{
    float2 q = abs(p) - half + radius;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;
}

[shader("fragment")]
GBuffer fsMain(Varyings input)
{
    // Shapes need no texture or text derivatives, which otherwise run across their whole screen-sized quads.
    if ((input.flags & SHAPE_FLAG) != 0u)
    {
        float4 tex = float4(1.0, 1.0, 1.0, 1.0);
        float2 local = input.texel, half = input.texelSize;
        uint ramp = input.flags & TEXTURE_MASK;
        if (ramp != NO_TEXTURE)
        {
            // TexMin holds the atlas origin of the ramp. Keep its full height when the shape is cropped.
            uint width, height;
            uTextures[NonUniformResourceIndex(ramp)].GetDimensions(width, height);
            bool across = (input.flags & CORNER_FLAG) != 0u;
            float along = saturate(across ? 0.5 + local.x / max(2.0 * half.x, 0.0001)
                                           : 0.5 - local.y / max(2.0 * half.y, 0.0001));
            // Keep in step with the 128 rows in UISurfaceStyles.
            float2 uv = (input.shape + float2(0.5, min(along * 128.0, 127.5))) / float2(width, height);
            tex = uTextures[NonUniformResourceIndex(ramp)].SampleLevel(uv, 0.0);
            tex.a *= saturate(0.5 - roundBox(local, half, input.ring));
        }
        else if (input.shape.y > 0.0)
        {
            // A shadow, solid inside of a box as far in from its edge as it fades and fading out from there, eased so
            // it has no line where it starts. The same as the soft discs and edges it was made of
            float reach = max(input.ring, 0.0001);
            float2 inner = max(half - reach, 0.0);
            float t = saturate(1.0 - length(max(abs(local) - inner, 0.0)) / reach);
            tex.a = t * t * (3.0 - 2.0 * t);
        }
        else
        {
            // In the box by half a pixel either side of its edge, and for an edge outside of the box inside of it
            float outside = roundBox(local, half, input.ring);
            tex.a = saturate(0.5 - outside);
            float thickness = input.shape.x;
            if (thickness > 0.0)
            {
                float hole = roundBox(local, max(half - thickness, 0.0), max(input.ring - thickness, 0.0));
                tex.a *= saturate(0.5 + hole);
            }
        }
        float4 result = tex * input.color;
        if (result.a <= 0.0) discard;
        return writeFlat(result, 0.0);
    }

    uint texture = input.flags & TEXTURE_MASK;

    // A plain fill needs neither the shape math nor any texture derivatives.
    if (texture == NO_TEXTURE && (input.flags & (FIELD_FLAG | CORNER_FLAG)) == 0u)
    {
        if (input.color.a <= 0.0) discard;
        return writeFlat(input.color, 0.0);
    }

    // Rasterized atlas glyphs are 1:1 texel-to-pixel on a single mip level and need no derivatives or SampleGrad.
    if (texture != NO_TEXTURE
        && (input.flags & (GLYPH_FLAG | SUBPIXEL_ERASE_FLAG | SUBPIXEL_INK_FLAG)) != 0u
        && (input.flags & (SMOOTH_FLAG | FIELD_FLAG | CORNER_FLAG)) == 0u)
    {
        float2 uv = input.texel * input.texelSize;
        float4 tex = uTextures[NonUniformResourceIndex(texture)].SampleLevel(uv, 0.0);
        if ((input.flags & (SUBPIXEL_ERASE_FLAG | SUBPIXEL_INK_FLAG)) != 0u)
        {
            float3 colour = input.color.rgb;
            float3 ink = saturate(glyphInk3(tex.rgb, input.shape.x) * input.color.a);
            if (max(ink.r, max(ink.g, ink.b)) <= 0.0) discard;
            float3 said = (input.flags & SUBPIXEL_ERASE_FLAG) != 0u ? ink : colour * ink;
            return writeFlat(float4(said, 0.0), 0.0);
        }

        float4 result = float4(input.color.rgb, glyphInk(tex.r, input.shape.x) * input.color.a);
        if (result.a <= 0.0) discard;
        return writeFlat(result, 0.0);
    }

    // Worked out up front, outside of any branch, so the derivatives are always well defined (see sprites.slang)
    float2 box = clamp(fwidth(input.texel), float2(0.00001, 0.00001), float2(1.0, 1.0));
    float fromMiddle = length(input.texel);
    float cornerPixel = max(fwidth(fromMiddle), 0.00001);
    float2 uv = input.texel * input.texelSize;
    float2 uvAcross = ddx(uv), uvDown = ddy(uv);
    float texelsAPixel = max(length(ddx(input.texel)), length(ddy(input.texel)));

    if ((input.flags & ROTATED_IMAGE_FLAG) != 0u && (any(uv < 0.0) || any(uv > 1.0)))
        discard;

    float4 tex = float4(1.0, 1.0, 1.0, 1.0);
    // A field with its slope supplied only uses the four samples below. Sampling the colour here makes a fifth
    // texture read whose value is thrown away, including the expensive gradient path on mobile GPUs.
    if (texture != NO_TEXTURE && ((input.flags & FIELD_FLAG) == 0u || input.ring <= 0.0))
    {
        tex = (input.flags & SMOOTH_FLAG) != 0u && (input.flags & FIELD_FLAG) == 0u
            ? smoothTexel(uTextures[NonUniformResourceIndex(texture)], input.texel, box)
            : uTextures[NonUniformResourceIndex(texture)].SampleGrad(uv, uvAcross, uvDown);
    }

    // A subpixel letter's half, each stripe's coverage bent the way a grey letter's is and faded with the item
    if ((input.flags & (SUBPIXEL_ERASE_FLAG | SUBPIXEL_INK_FLAG)) != 0u)
    {
        float3 colour = input.color.rgb;
        float3 ink = saturate(glyphInk3(tex.rgb, input.shape.x) * input.color.a);
        if (max(ink.r, max(ink.g, ink.b)) <= 0.0) discard;
        float3 said = (input.flags & SUBPIXEL_ERASE_FLAG) != 0u ? ink : colour * ink;
        return writeFlat(float4(said, 0.0), 0.0);
    }

    // The texture only says where the ink is (fonts), the colour is all the item's
    if ((input.flags & COVERAGE_FLAG) != 0u) tex = float4(1.0, 1.0, 1.0, tex.a);

    // A letter made at its size, one texel to the pixel
    if ((input.flags & GLYPH_FLAG) != 0u) tex = float4(1.0, 1.0, 1.0, glyphInk(tex.r, input.shape.x));

    // Text out of a distance field, four samples to the pixel (see sprites.slang for why)
    float field = tex.r;
    float fieldPixel = max(fwidth(field), 0.0001);
    if ((input.flags & FIELD_FLAG) != 0u)
    {
        float pixel = input.ring > 0.0 ? max(input.ring * texelsAPixel, 0.0001) : fieldPixel;
        float edge = clamp(pixel * 0.65, 0.02, 0.45);
        float middle = (input.flags & BOLD_FLAG) != 0u ? 0.5 - 0.5 * BOLD_GROWTH : 0.5;

        float ink = 0.0;
        ink += clamp((uTextures[NonUniformResourceIndex(texture)].SampleLevel(uv + uvAcross * 0.125 + uvDown * 0.375, 0.0).r - middle) / edge + 0.5, 0.0, 1.0);
        ink += clamp((uTextures[NonUniformResourceIndex(texture)].SampleLevel(uv - uvAcross * 0.375 + uvDown * 0.125, 0.0).r - middle) / edge + 0.5, 0.0, 1.0);
        ink += clamp((uTextures[NonUniformResourceIndex(texture)].SampleLevel(uv + uvAcross * 0.375 - uvDown * 0.125, 0.0).r - middle) / edge + 0.5, 0.0, 1.0);
        ink += clamp((uTextures[NonUniformResourceIndex(texture)].SampleLevel(uv - uvAcross * 0.125 - uvDown * 0.375, 0.0).r - middle) / edge + 0.5, 0.0, 1.0);

        tex = float4(1.0, 1.0, 1.0, glyphInk(ink * 0.25, input.shape.x));
    }

    // A quarter of a disc or arc (e.g. squiggles), see sprites.slang
    if ((input.flags & CORNER_FLAG) != 0u)
    {
        float inside = clamp((1.0 - fromMiddle) / cornerPixel + 0.5, 0.0, 1.0);
        float pastHole = input.ring < 1.0 ? clamp((fromMiddle - (1.0 - input.ring)) / cornerPixel + 0.5, 0.0, 1.0) : 1.0;
        tex.a *= inside * pastHole;
    }

    float4 result = tex * input.color;
    if (result.a <= 0.0) discard;

    // Flat, the UI isn't lit, and wide open to the ambient light the way a sprite that casts no shadow is
    GBuffer output = writeFlat(result, 0.0);
    output.material.g = packOcclusion(1.0);
    output.material.b = 0.0;
    return output;
}
