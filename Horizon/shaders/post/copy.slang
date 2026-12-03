// The picture as it is, for an effect that has nothing to do to it this frame.
// When uLinearize != 0 (presenting extended-sRGB UI onto a linear scRGB/EDR swapchain),
// converts premultiplied extended sRGB into premultiplied extended linear sRGB while
// keeping uLinearize == 0 bit-identical for SDR and offscreen copies.

#include <common/screen.slang>

struct Params
{
    int uLinearize;
};

BIND_UNIFORM(1) ConstantBuffer<Params> params;
BIND_TEXTURE(0) Sampler2D uSource;

float srgbChannelToLinear(float c)
{
    float a = abs(c);
    float lin = a <= 0.04045 ? a / 12.92 : pow((a + 0.055) / 1.055, 2.4);
    return c < 0.0 ? -lin : lin;
}

float3 srgbToLinearExtended(float3 c)
{
    return float3(srgbChannelToLinear(c.r), srgbChannelToLinear(c.g), srgbChannelToLinear(c.b));
}

[shader("fragment")]
float4 fsMain(ScreenVaryings input) : SV_Target0
{
    float4 sample = uSource.Sample(input.texCoords);
    if (params.uLinearize != 0)
    {
        float a = saturate(sample.a);
        if (a > 1e-5)
            sample.rgb = srgbToLinearExtended(sample.rgb / a) * a;
        else
            sample.rgb = float3(0.0, 0.0, 0.0);
        sample.a = a;
    }
    return sample;
}
