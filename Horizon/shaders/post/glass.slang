// A pane of glass, what is behind a component blurred and laid inside its bounds with round corners, for a UI that
// draws in goes (see UIGlassPass). One triangle over the lot and everything outside the pane thrown away, which for a
// few panes a frame is cheaper than it sounds. The corners are worked out per pixel like the UI's own boxes, so the
// glass and the box painted over it have the same edge.
//
// Two kinds of it. With no bevel width it's frosted, the blur laid flat. With a bevel width it's liquid, after
// naughtyduk/liquidGL's optical model: center magnification, smooth bevel refraction with a steep pow(edge, 10) lip,
// bidirectional RGB chromatic dispersion, and screen/multiply dye tinting. Unlike liquidGL the bend goes straight
// across the nearest edge (lensNormal) rather than along the line from the middle, so every side bends alike.

#include <common/screen.slang>

struct Params
{
    float4 uRect;        //   0: pane min/max in pixels from top-left
    float4 uClip;        //  16: clip min/max in pixels from top-left
    float4 uSharpRect;   //  32: crop of uSharp in full-res pixels (xy = origin, zw = size)
    float4 uTint;        //  48: rgb = dye colour, a = dye strength
    float2 uTexel;       //  64: 1.0 / full output size
    float  uRadius;      //  72: corner radius in pixels
    float  uOpacity;     //  76: pane opacity [0..1]
    float  uShare;       //  80: GaussianBlur.Share(blurRadius) [0..1]
    float  uRefraction;  //  84: smooth bevel refraction in pixels
    float  uBevelDepth;  //  88: pow(edge, 10) steep lip depth in pixels
    float  uBevelWidth;  //  92: bevel width in pixels (0 = flat frosted)
    float  uMagnify;     //  96: center magnification (>= 1.0)
    float  uAberration;  // 100: bidirectional RGB chromatic dispersion factor
    float2 uPointer;     // 104: pointer position in pixels from top-left (off-screen when inactive)
    float  uHeadroom;    // 112: effective EDR/HDR display headroom (1.0 for SDR, > 1.0 for HDR/EDR)
    float  uAcrylic;     // 116: 1 in-app acrylic instead of frosted or liquid glass, 2 see-through to the window's system acrylic
    float  _pad1;        // 120
    float  _pad2;        // 124 (total 128 bytes)
};

BIND_UNIFORM(1) ConstantBuffer<Params> params;
BIND_TEXTURE(0) Sampler2D uSource;
BIND_TEXTURE(1) Sampler2D uSharp;

// Exact 2D rounded-box signed distance (negative inside, 0 on boundary, positive outside)
float roundedBoxDistance(float2 p, float2 extent, float radius)
{
    float2 q = abs(p) - (extent - radius);
    return length(max(q, float2(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

// Which way the nearest edge of the lens is. Straight out of a straight edge and round a corner with its curve. The
// lens is the pane with its corners at least as round as the bevel is wide (see fsMain), so inside the bevel there is
// no diagonal where two edges are as near as each other, and no seam down a corner the way a picture frame has one.
// liquidGL bends along the line from the middle of the pane instead, which on anything wider than it is tall slides
// what is behind a long edge along that edge rather than across it, one way left of the middle and the other right.
float2 lensNormal(float2 p, float2 b, float r)
{
    float2 q = abs(p) - b + r;
    float2 s = float2(p.x < 0.0 ? -1.0 : 1.0, p.y < 0.0 ? -1.0 : 1.0);
    float2 m = max(q, float2(0.0, 0.0));
    float l = length(m);
    if (l > 0.0)
        return s * (m / l);
    return s * (q.x > q.y ? float2(1.0, 0.0) : float2(0.0, 1.0));
}

// A place past the edge of the picture folded back into it, the way a mirror at the edge would show it. A pane that
// sits against the side of the window bends there like it does everywhere else, rather than not at all.
float2 mirrored(float2 uv)
{
    uv = abs(uv);
    return float2(1.0, 1.0) - abs(float2(1.0, 1.0) - uv);
}

float2 sharpUV(float2 fullUV)
{
    float2 px = fullUV / params.uTexel - params.uSharpRect.xy;
    float2 uv = px / params.uSharpRect.zw;
    float2 halfTexel = 0.5 / params.uSharpRect.zw;
    return clamp(uv, halfTexel, float2(1.0, 1.0) - halfTexel);
}

// Applies subtle optical vibrancy saturation boost and light-screen / dark-multiply dye tinting.
float3 dye(float3 c)
{
    float lum = dot(c, float3(0.2126, 0.7152, 0.0722));
    c = max(float3(0.0, 0.0, 0.0), lerp(float3(lum, lum, lum), c, 1.22));
    if (params.uTint.a <= 0.001)
        return c;
    float3 t = params.uTint.rgb;
    float light = dot(t, float3(0.2126, 0.7152, 0.0722));
    // Extended-range screen blend: equivalent to 1 - (1 - c)*(1 - t) on [0..1] without inverting HDR values > 1.0.
    float3 dyed = light > 0.5 ? c + t * max(1.0 - c, 0.0) : c * t;
    return lerp(c, dyed, params.uTint.a);
}

// Smooth exponential soft-knee highlight compression from 0.85 -> 1.0 for SDR output.
float3 softKneeSdr(float3 color)
{
    const float knee = 0.85;
    float3 c = max(color, 0.0);
    float peak = max(c.r, max(c.g, c.b));
    if (peak <= knee)
        return c;
    float rolled = knee + (1.0 - knee) * (1.0 - exp(-(peak - knee) / (1.0 - knee)));
    return c * (rolled / peak);
}

// Applies specular Fresnel highlights over an SDR-bounded frosted body: scales specular lip up to min(headroom, 2.4)
// on HDR/EDR displays, or rolls off smoothly (0.85 -> 1.0) on SDR displays.
float3 finishGlass(float3 body, float3 specular, float headroom)
{
    float3 base = clamp(body, 0.0, 1.0);
    if (headroom > 1.001)
    {
        float lipCap = min(headroom, 2.4);
        float specScale = lerp(1.0, lipCap, 0.65);
        float3 combined = base + max(specular, 0.0) * specScale;
        float peak = max(combined.r, max(combined.g, combined.b));
        if (peak > lipCap)
            combined *= lipCap / peak;
        return combined;
    }

    return softKneeSdr(base + max(specular, 0.0));
}

// 5-tap crisp cross sample of the sharp backdrop, matching liquidGL when u_frost == 0.
float3 sampleSharp5(float2 uv)
{
    float2 uvMin = params.uTexel * 0.5;
    float2 uvMax = float2(1.0, 1.0) - uvMin;
    float2 dx = float2(params.uTexel.x, 0.0);
    float2 dy = float2(0.0, params.uTexel.y);
    float3 sum = uSharp.Sample(sharpUV(clamp(uv, uvMin, uvMax))).rgb;
    sum += uSharp.Sample(sharpUV(clamp(uv + dx, uvMin, uvMax))).rgb;
    sum += uSharp.Sample(sharpUV(clamp(uv - dx, uvMin, uvMax))).rgb;
    sum += uSharp.Sample(sharpUV(clamp(uv + dy, uvMin, uvMax))).rgb;
    sum += uSharp.Sample(sharpUV(clamp(uv - dy, uvMin, uvMax))).rgb;
    return sum / 5.0;
}

// Samples the unbent glass colour, skipping whichever texture has negligible weight.
float3 sampleFlat(float2 uv, float share)
{
    float2 uvMin = params.uTexel * 0.5;
    float2 uvMax = float2(1.0, 1.0) - uvMin;
    uv = clamp(uv, uvMin, uvMax);
    if (share >= 0.999)
        return uSource.Sample(uv).rgb;
    if (share <= 0.001)
        return sampleSharp5(uv);
    return lerp(sampleSharp5(uv), uSource.Sample(uv).rgb, share);
}

// What is behind one place, the blur and the sharp picture mixed by the share of the blur, one tap of each
float3 sampleOne(float2 uv)
{
    uv = clamp(uv, params.uTexel * 0.5, float2(1.0, 1.0) - params.uTexel * 0.5);
    if (params.uShare >= 0.999)
        return uSource.Sample(uv).rgb;
    if (params.uShare <= 0.001)
        return uSharp.Sample(sharpUV(uv)).rgb;
    return lerp(uSharp.Sample(sharpUV(uv)).rgb, uSource.Sample(uv).rgb, params.uShare);
}

// The same with its colours parted, red short of the place and blue past it
float3 sampleParted(float2 uv, float2 chroma)
{
    if (params.uAberration <= 0.0001)
        return sampleOne(uv);
    return float3(sampleOne(uv - chroma).r, sampleOne(uv).g, sampleOne(uv + chroma).b);
}

float3 inAppAcrylic(float2 uv, float2 pixel)
{
    float4 app = uSource.Sample(clamp(uv, params.uTexel * 0.5, 1.0 - params.uTexel * 0.5));
    bool light = dot(params.uTint.rgb, float3(0.2126, 0.7152, 0.0722)) > 0.5;
    float tint = light ? 0.98824 : 0.17255;
    // The capture contains premultiplied app pixels. Cover any unpainted area with the solid tint.
    float3 backing = saturate(app.rgb + tint * (1.0 - app.a));
    const float exclusion = 0.08;
    float3 contrast = backing + exclusion - 2.0 * backing * exclusion;
    float3 luminosity = lerp(contrast, tint, light ? 0.85 : 0.96);
    float3 colour = lerp(luminosity, tint, light ? 0.0 : 0.15);
    // Stable, screen-space grain to mask banding without temporal redraws.
    float noise = frac(52.9829189 * frac(dot(floor(pixel), float2(0.06711056, 0.00583715)))) - 0.5;
    return saturate(colour + noise * 0.025);
}

// Acrylic that replaces what the UI drew under the pane (blending is off), premultiplied, so the system acrylic of the
// window behind shows through it. The tint is the pane's own colour, a flyout's density over the window's thinner one.
// The edge's coverage is cut at half, there being nothing under it to blend with.
float4 seeThroughAcrylic(float2 pixel, float coverage)
{
    if (coverage < 0.5)
        discard;

    float3 tint = params.uTint.rgb;
    bool light = dot(tint, float3(0.2126, 0.7152, 0.0722)) > 0.5;
    float alpha = (light ? 0.72 : 0.80) * params.uOpacity;
    float noise = frac(52.9829189 * frac(dot(floor(pixel), float2(0.06711056, 0.00583715)))) - 0.5;
    float3 colour = saturate(tint + noise * 0.02);
    return float4(colour * alpha, alpha);
}

[shader("fragment")]
float4 fsMain(ScreenVaryings input) : SV_Target0
{
    float2 p = input.position.xy;
    if (any(p < params.uClip.xy) || any(p > params.uClip.zw))
        discard;

    float2 middle = (params.uRect.xy + params.uRect.zw) * 0.5;
    float2 extent = max((params.uRect.zw - params.uRect.xy) * 0.5, float2(0.0, 0.0));
    float minExtent = max(min(extent.x, extent.y), 1.0);
    float radius = min(params.uRadius, minExtent);
    float2 local = p - middle;

    float d = roundedBoxDistance(local, extent, radius);
    float coverage = saturate(0.5 - d) * params.uOpacity;
    if (coverage <= 0.0)
        discard;

    float mag = max(params.uMagnify, 0.001);
    float2 mapped = (middle + local / mag) * params.uTexel;

    if (params.uAcrylic > 1.5)
        return seeThroughAcrylic(p, coverage);
    if (params.uAcrylic > 0.5)
        return float4(inAppAcrylic(mapped, p), coverage);

    if (params.uAcrylic < -0.5)
        return float4(dye(sampleFlat(mapped, params.uShare)), coverage);

    float headroom = params.uHeadroom > 0.001 ? params.uHeadroom : 1.0;

    float bevelPx = params.uBevelWidth;
    if (bevelPx <= 0.0)
    {
        float3 frostedBase = dye(sampleFlat(mapped, params.uShare));
        float flatIsLight = step(0.55, dot(frostedBase, float3(0.2126, 0.7152, 0.0722)));
        float2 nFlat = lensNormal(local, extent, max(radius, 1.0));
        float flatDot = dot(nFlat, float2(-0.4472136, -0.8944272));
        float flatRimSharp = exp(-max(-d - 0.35, 0.0) * 1.85);
        float flatRimWide = exp(-max(-d - 0.5, 0.0) * 0.75);
        float flatKey = pow(saturate(flatDot * 0.6 + 0.4), 1.4);
        float flatBounce = pow(saturate(-flatDot), 2.0);
        float3 flatCatch = float3(1.03, 1.00, 0.96) * (flatRimSharp * (0.08 + 0.14 * flatKey) + flatRimWide * 0.04 * flatKey);
        float3 flatCool = float3(0.64, 0.85, 1.00) * (flatRimWide * flatBounce * 0.09);
        float flatShadow = flatIsLight * flatRimSharp * pow(saturate(-flatDot), 1.6) * 0.045;
        float3 frosted = finishGlass(frostedBase * (1.0 - flatShadow), (flatCatch + flatCool) * lerp(1.0, 0.80, flatIsLight), headroom);
        return float4(frosted, coverage);
    }

    // The lens is the pane with corners no tighter than its bevel is wide, a square pane's glass still rounds its
    // corners the way a drop of water does. In the tip of a square corner, outside that lens, the bend is at its most
    float lensRadius = min(max(radius, bevelPx), minExtent);
    float t = saturate(-roundedBoxDistance(local, extent, lensRadius) / bevelPx);
    float edge = 1.0 - t * t * (3.0 - 2.0 * t);
    if (edge <= 0.0)
        return float4(clamp(dye(sampleFlat(mapped, params.uShare)), 0.0, 1.0), coverage);

    // The same bend on every side: as far as the depth under the edge says, straight across the nearest edge
    float lip = pow(edge, 9.0);
    float offsetPx = edge * params.uRefraction + lip * edge * params.uBevelDepth;
    float2 dir = lensNormal(local, extent, lensRadius);
    float2 offset = dir * offsetPx * params.uTexel;
    float2 sampleUV = mirrored(mapped + offset);

    // The colours part along the bend, red short of it and blue past it. Mirrored places keep the bend's own way
    float2 chroma = mirrored(mapped + offset * (1.0 + params.uAberration)) - sampleUV;

    // How many pixels of what is behind one pixel of the rim takes in, across the edge: the bend grows faster than
    // the pane does there, so the rim shows a strip squeezed thin. Read at one place that was every other line of a
    // page of text and none of the ones between, a shimmer of stripes. It is read at as many places as it takes in
    float squeeze = 1.0 / mag + (params.uRefraction + 10.0 * lip * params.uBevelDepth) * 6.0 * t * (1.0 - t) / bevelPx;
    int taps = clamp(int(ceil(squeeze)), 1, 12);
    float3 colour = float3(0.0, 0.0, 0.0);
    float2 along = dir * params.uTexel * squeeze / float(taps);
    // Pair consecutive sub-texel taps at their midpoint via bilinear filtering, halving sample count while preserving the bevel average.
    float halfSpan = 0.5 * float(taps - 1);
    for (int i = 0; i + 1 < taps; i += 2)
        colour += 2.0 * sampleParted(mirrored(sampleUV + along * (float(i) + 0.5 - halfSpan)), chroma);
    if ((taps & 1) != 0)
        colour += sampleParted(mirrored(sampleUV + along * halfSpan), chroma);
    colour /= float(taps);

    float3 dyed = dye(colour);
    float isLight = step(0.55, dot(dyed, float3(0.2126, 0.7152, 0.0722)));

    // Inner meniscus thickness absorption ring just inside the bright outer lip gives curved glass physical depth.
    float meniscus = exp(-pow((t - 0.16) / 0.11, 2.0));
    dyed *= 1.0 - meniscus * lerp(0.09, 0.055, isLight);

    // Dual-lobe directional Fresnel with warm key highlight, opposite cool sky bounce, and subtle shadow separation on light backdrops.
    float lightDot = dot(dir, float2(-0.4472136, -0.8944272));
    float rimSharp = exp(-max(-d - 0.35, 0.0) * 1.85);
    float rimWide = exp(-max(-d - 0.5, 0.0) * 0.65);
    float rimBand = rimSharp * 0.65 + rimWide * 0.35;
    float keyLight = pow(saturate(lightDot * 0.6 + 0.4), 1.5);
    float sheen = pow(edge, 3.0);
    float domeSpec = pow(saturate(lightDot), 1.6) * sheen * lerp(0.13, 0.09, isLight);
    float caustic = exp(-pow((t - 0.26) / 0.16, 2.0)) * pow(saturate(-lightDot), 1.4) * lerp(0.06, 0.04, isLight);
    float rimWarm = (rimSharp * (0.10 + 0.28 * keyLight) + rimWide * (0.05 + 0.12 * keyLight)) * lerp(1.0, 0.82, isLight);
    float rimCool = pow(saturate(-lightDot), 2.2) * (sheen * 0.065 + rimBand * 0.11) * lerp(1.0, 0.78, isLight);
    float shadowRim = isLight * rimSharp * pow(saturate(-lightDot), 1.6) * 0.075;
    float ptrProx = saturate(1.0 - length(p - params.uPointer) / max(bevelPx * 10.0, 110.0));
    float ptrGlint = ptrProx * ptrProx * (rimBand * 0.24 + sheen * 0.12);
    float3 warmSplit = float3(1.03, 1.00, 0.96) * (rimWarm + domeSpec + caustic + ptrGlint);
    float3 coolSplit = float3(0.64, 0.85, 1.00) * rimCool;
    dyed = finishGlass(dyed * (1.0 - shadowRim), warmSplit + coolSplit, headroom);
    return float4(dyed, coverage);
}
