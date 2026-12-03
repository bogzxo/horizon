using System.Buffers.Binary;
using System.IO.Compression;
using System.Numerics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;

using Horizon.Core;
using Horizon.Graphics;
using Horizon.Graphics.Vulkan;
using Horizon.Platform;
using Horizon.Platform.Desktop;
using Horizon.Rendering;
using Horizon.Rendering.PostProcessing;
using Horizon.Rendering.Spriting;
using Horizon.UI.Drawing;

using Silk.NET.Vulkan;

namespace Horizon.Tests.Graphics;

[Collection("PlatformPower")]
public sealed class HdrPipelineTests
{
    /* 1. DisplayColorInfo, WindowManager color contract & Windows headroom math */

    [Fact]
    public void DisplayColorInfo_SdrDefaultsAndEffectiveHeadroom()
    {
        DisplayColorInfo sdr = DisplayColorInfo.Sdr;
        Assert.False(sdr.IsHdrActive);
        Assert.Equal(1.0f, sdr.CurrentHeadroom);
        Assert.Equal(1.0f, sdr.MaxPotentialHeadroom);
        Assert.Equal(80.0f, sdr.SdrWhiteNits);
        Assert.Equal(DisplayColorGamut.Srgb, sdr.Gamut);
        Assert.Equal(1.0f, sdr.EffectiveHeadroom);

        // Inactive HDR always reports 1.0 effective headroom regardless of CurrentHeadroom
        var inactiveHigh = new DisplayColorInfo(false, 4.5f, 4.5f, 200.0f, DisplayColorGamut.Rec2020);
        Assert.Equal(1.0f, inactiveHigh.EffectiveHeadroom);

        // Active HDR clamps sub-unity / NaN headroom to 1.0 and preserves > 1.0 headroom
        var hdrNormal = new DisplayColorInfo(true, 3.75f, 5.0f, 240.0f, DisplayColorGamut.ExtendedLinearSrgb);
        Assert.Equal(3.75f, hdrNormal.EffectiveHeadroom);

        var hdrLow = new DisplayColorInfo(true, 0.5f, 1.0f, 80.0f, DisplayColorGamut.Rec2020);
        Assert.Equal(1.0f, hdrLow.EffectiveHeadroom);

        var hdrNaN = new DisplayColorInfo(true, float.NaN, 2.0f, 80.0f, DisplayColorGamut.DisplayP3);
        Assert.Equal(1.0f, hdrNaN.EffectiveHeadroom);
    }

    [Fact]
    public void WindowManager_ResolveHdrEnabled_RespectsEnvOverrides()
    {
        Assert.False(WindowManager.ResolveHdrEnabled(true, "off"));
        Assert.False(WindowManager.ResolveHdrEnabled(true, "OFF"));
        Assert.False(WindowManager.ResolveHdrEnabled(true, "0"));
        Assert.False(WindowManager.ResolveHdrEnabled(true, "false"));

        Assert.True(WindowManager.ResolveHdrEnabled(false, "on"));
        Assert.True(WindowManager.ResolveHdrEnabled(false, "ON"));
        Assert.True(WindowManager.ResolveHdrEnabled(false, "1"));
        Assert.True(WindowManager.ResolveHdrEnabled(false, "true"));

        Assert.True(WindowManager.ResolveHdrEnabled(true, null));
        Assert.False(WindowManager.ResolveHdrEnabled(false, null));
        Assert.True(WindowManager.ResolveHdrEnabled(true, ""));
        Assert.False(WindowManager.ResolveHdrEnabled(false, "auto"));
    }

    [Fact]
    public void WindowManager_PublishDisplayColor_NotifiesOnlyOnChange()
    {
        DisplayColorInfo original = WindowManager.DisplayColor;
        var received = new List<DisplayColorInfo>();
        void Handler(DisplayColorInfo info) => received.Add(info);

        WindowManager.DisplayColorChanged += Handler;
        try
        {
            var hdr = new DisplayColorInfo(true, 4.0f, 5.0f, 240.0f, DisplayColorGamut.ExtendedLinearSrgb);
            WindowManager.PublishDisplayColor(hdr);
            WindowManager.PublishDisplayColor(hdr); // duplicate should not re-fire

            Assert.Equal(hdr, WindowManager.DisplayColor);
            Assert.Single(received);
            Assert.Equal(hdr, received[0]);
        }
        finally
        {
            WindowManager.DisplayColorChanged -= Handler;
            WindowManager.PublishDisplayColor(original);
        }
    }

    [Fact]
    public void WindowsColorInfo_ComputesSdrWhiteClampingAndHdrHeadroom()
    {
        // SDR white level 3000 => (3000 / 1000) * 80 = 240 nits; peak 1200 nits => 5.0x headroom
        DisplayColorInfo hdr = DesktopWindow.ComputeWindowsColorInfo(
            hasDisplayConfig: true,
            advancedColorEnabled: true,
            rawSdrWhiteLevel: 3000,
            hasDxgi: true,
            dxgiColorSpace: 12, // DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020
            maxLuminance: 1200.0f,
            maxFullFrameLuminance: 600.0f);

        Assert.True(hdr.IsHdrActive);
        Assert.Equal(240.0f, hdr.SdrWhiteNits, precision: 3);
        Assert.Equal(5.0f, hdr.CurrentHeadroom, precision: 3);
        Assert.Equal(5.0f, hdr.EffectiveHeadroom, precision: 3);
        Assert.Equal(DisplayColorGamut.Rec2020, hdr.Gamut);

        // Extended linear sRGB color space + high raw white clamped to 480 nits
        DisplayColorInfo scRgb = DesktopWindow.ComputeWindowsColorInfo(
            hasDisplayConfig: true,
            advancedColorEnabled: true,
            rawSdrWhiteLevel: 10000,
            hasDxgi: true,
            dxgiColorSpace: 1, // DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709
            maxLuminance: 960.0f,
            maxFullFrameLuminance: 480.0f);

        Assert.True(scRgb.IsHdrActive);
        Assert.Equal(480.0f, scRgb.SdrWhiteNits, precision: 3);
        Assert.Equal(2.0f, scRgb.CurrentHeadroom, precision: 3);
        Assert.Equal(DisplayColorGamut.ExtendedLinearSrgb, scRgb.Gamut);

        // Low raw SDR white clamped to 80 nits, HDR inactive
        DisplayColorInfo sdr = DesktopWindow.ComputeWindowsColorInfo(
            hasDisplayConfig: true,
            advancedColorEnabled: false,
            rawSdrWhiteLevel: 500,
            hasDxgi: true,
            dxgiColorSpace: 0,
            maxLuminance: 400.0f,
            maxFullFrameLuminance: 300.0f);

        Assert.False(sdr.IsHdrActive);
        Assert.Equal(80.0f, sdr.SdrWhiteNits, precision: 3);
        Assert.Equal(1.0f, sdr.EffectiveHeadroom);
        Assert.Equal(DisplayColorGamut.Srgb, sdr.Gamut);
    }

    /* 2. Swapchain format selection, PixelFormat.Rgb10A2, and WindowFormatKey */

    [Fact]
    public void Swapchain_ChooseSurfaceFormat_PrefersHdrWhenEnabledAndSupported()
    {
        SurfaceFormatKHR[] formats =
        [
            new(Format.B8G8R8A8Unorm, ColorSpaceKHR.SpaceSrgbNonlinearKhr),
            new(Format.A2B10G10R10UnormPack32, ColorSpaceKHR.SpaceHdr10ST2084Ext),
            new(Format.R16G16B16A16Sfloat, ColorSpaceKHR.SpaceExtendedSrgbLinearExt),
        ];

        // SDR by default
        SurfaceFormatKHR sdr = Swapchain.ChooseSurfaceFormat(formats, preferHdr: false, hasSwapchainColorspace: true);
        Assert.Equal(Format.B8G8R8A8Unorm, sdr.Format);
        Assert.Equal(ColorSpaceKHR.SpaceSrgbNonlinearKhr, sdr.ColorSpace);

        // HDR requested + extension supported => picks FP16 scRGB/EDR first
        SurfaceFormatKHR fp16 = Swapchain.ChooseSurfaceFormat(formats, preferHdr: true, hasSwapchainColorspace: true);
        Assert.Equal(Format.R16G16B16A16Sfloat, fp16.Format);
        Assert.Equal(ColorSpaceKHR.SpaceExtendedSrgbLinearExt, fp16.ColorSpace);

        // HORIZON_HDR=off overrides preferHdr=true
        SurfaceFormatKHR forcedOff = Swapchain.ChooseSurfaceFormat(formats, preferHdr: true, hasSwapchainColorspace: true, hdrEnvOverride: "off");
        Assert.Equal(Format.B8G8R8A8Unorm, forcedOff.Format);

        // HORIZON_HDR=on overrides preferHdr=false
        SurfaceFormatKHR forcedOn = Swapchain.ChooseSurfaceFormat(formats, preferHdr: false, hasSwapchainColorspace: true, hdrEnvOverride: "on");
        Assert.Equal(Format.R16G16B16A16Sfloat, forcedOn.Format);

        // Missing VK_EXT_swapchain_colorspace stays SDR even when preferHdr=true
        SurfaceFormatKHR noExt = Swapchain.ChooseSurfaceFormat(formats, preferHdr: true, hasSwapchainColorspace: false);
        Assert.Equal(Format.B8G8R8A8Unorm, noExt.Format);

        // Falls back to RGB10A2 HDR10 when FP16 isn't offered
        SurfaceFormatKHR[] hdr10Only =
        [
            new(Format.B8G8R8A8Unorm, ColorSpaceKHR.SpaceSrgbNonlinearKhr),
            new(Format.A2B10G10R10UnormPack32, ColorSpaceKHR.SpaceHdr10ST2084Ext),
        ];
        SurfaceFormatKHR hdr10 = Swapchain.ChooseSurfaceFormat(hdr10Only, preferHdr: true, hasSwapchainColorspace: true);
        Assert.Equal(Format.A2B10G10R10UnormPack32, hdr10.Format);
        Assert.Equal(ColorSpaceKHR.SpaceHdr10ST2084Ext, hdr10.ColorSpace);
    }

    [Fact]
    public void PixelFormatRgb10A2_And_WindowFormatKey_AreDistinct()
    {
        Assert.Equal(Format.A2B10G10R10UnormPack32, GraphicsDevice.MapPixelFormat(PixelFormat.Rgb10A2, Format.D24UnormS8Uint));
        Assert.Equal(4, new TextureDefinition(PixelFormat.Rgb10A2).BytesPerTexel);

        ulong keySdr = GraphicsDevice.ComputeWindowFormatKey(Format.B8G8R8A8Unorm);
        ulong keyFp16 = GraphicsDevice.ComputeWindowFormatKey(Format.R16G16B16A16Sfloat);
        ulong keyRgb10 = GraphicsDevice.ComputeWindowFormatKey(Format.A2B10G10R10UnormPack32);

        Assert.NotEqual(keySdr, keyFp16);
        Assert.NotEqual(keySdr, keyRgb10);
        Assert.NotEqual(keyFp16, keyRgb10);
    }

    /* 3. ReadPixels FP16 & RGB10A2 conversion helpers */

    [Fact]
    public void ConvertRgba16FToSrgb8_HandlesLinearMidtonesEdrAndEdgeCases()
    {
        Half[] srcHalves =
        [
            // Pixel 0: pure black, mid-gray linear (~0.214 => sRGB ~128), EDR > 1.0 (3.5 => 255), half alpha
            (Half)0.0f, (Half)0.214041f, (Half)3.5f, (Half)0.5f,
            // Pixel 1: negative scRGB, NaN, +Infinity, > 1.0 alpha
            (Half)(-0.5f), Half.NaN, Half.PositiveInfinity, (Half)2.0f,
            // Pixel 2: pure SDR white (1, 1, 1, 1)
            (Half)1.0f, (Half)1.0f, (Half)1.0f, (Half)1.0f,
        ];

        ReadOnlySpan<byte> srcBytes = MemoryMarshal.AsBytes(srcHalves.AsSpan());
        byte[] dst = new byte[3 * 4];
        GraphicsDevice.ConvertRgba16FToSrgb8(srcBytes, dst);

        // Pixel 0
        Assert.Equal(0, dst[0]);
        Assert.InRange(dst[1], 127, 128);
        Assert.Equal(255, dst[2]);
        Assert.InRange(dst[3], 127, 128);

        // Pixel 1 edge cases
        Assert.Equal(0, dst[4]);
        Assert.Equal(0, dst[5]);
        Assert.Equal(255, dst[6]);
        Assert.Equal(255, dst[7]);

        // Pixel 2
        Assert.Equal(255, dst[8]);
        Assert.Equal(255, dst[9]);
        Assert.Equal(255, dst[10]);
        Assert.Equal(255, dst[11]);
    }

    [Fact]
    public void ConvertRgba16FToFloat32_PreservesUnclampedEdrAndNegativeValues()
    {
        Half[] srcHalves =
        [
            (Half)4.0f, (Half)12.5f, (Half)(-0.25f), (Half)1.0f,
            (Half)0.0f, (Half)0.5f, (Half)2.25f, (Half)0.75f,
        ];

        float[] dst = new float[8];
        GraphicsDevice.ConvertRgba16FToFloat32(MemoryMarshal.AsBytes(srcHalves.AsSpan()), dst);

        Assert.Equal(4.0f, dst[0], precision: 3);
        Assert.Equal(12.5f, dst[1], precision: 2);
        Assert.Equal(-0.25f, dst[2], precision: 3);
        Assert.Equal(1.0f, dst[3], precision: 3);
        Assert.Equal(0.0f, dst[4], precision: 3);
        Assert.Equal(0.5f, dst[5], precision: 3);
        Assert.Equal(2.25f, dst[6], precision: 3);
        Assert.Equal(0.75f, dst[7], precision: 3);
    }

    [Fact]
    public void ConvertRgb10A2ToRgba8_UnpacksChannelsAccurately()
    {
        // A2B10G10R10: R bits 0..9, G bits 10..19, B bits 20..29, A bits 30..31
        uint p0 = (1023u) | (512u << 10) | (0u << 20) | (3u << 30);
        uint p1 = (0u) | (1023u << 10) | (256u << 20) | (1u << 30);
        uint p2 = (511u) | (0u << 10) | (1023u << 20) | (2u << 30);
        uint[] packed = [p0, p1, p2];

        byte[] dst = new byte[3 * 4];
        GraphicsDevice.ConvertRgb10A2ToRgba8(MemoryMarshal.AsBytes(packed.AsSpan()), dst);

        Assert.Equal(255, dst[0]);
        Assert.Equal(128, dst[1]);
        Assert.Equal(0, dst[2]);
        Assert.Equal(255, dst[3]);

        Assert.Equal(0, dst[4]);
        Assert.Equal(255, dst[5]);
        Assert.Equal(64, dst[6]);
        Assert.Equal(85, dst[7]);

        Assert.Equal(127, dst[8]);
        Assert.Equal(0, dst[9]);
        Assert.Equal(255, dst[10]);
        Assert.Equal(170, dst[11]);
    }

    /* 4. ImageFile.LoadFloat (.hdr & .exr) + Tone-mapped Load fallback */

    [Fact]
    public void ImageFile_IsHdrPath_MatchesHdrAndExrExtensions()
    {
        Assert.True(ImageFile.IsHdrPath("sky.hdr"));
        Assert.True(ImageFile.IsHdrPath("C:/assets/ENV_MAP.HDR"));
        Assert.True(ImageFile.IsHdrPath("studio.exr"));
        Assert.True(ImageFile.IsHdrPath("/tmp/render.EXR"));

        Assert.False(ImageFile.IsHdrPath("albedo.png"));
        Assert.False(ImageFile.IsHdrPath("photo.jpg"));
        Assert.False(ImageFile.IsHdrPath(""));
        Assert.False(ImageFile.IsHdrPath(null));
    }

    [Fact]
    public void ImageFile_LoadFloat_ReadsSyntheticRadianceHdr_AndFallbackLoadToneMaps()
    {
        const int width = 8;
        const int height = 2;
        var pixels = new (float R, float G, float B)[width * height];
        pixels[0] = (4.0f, 2.0f, 0.5f);
        pixels[1] = (0.0f, 0.0f, 0.0f);
        pixels[2] = (1.0f, 1.0f, 1.0f);
        for (int i = 3; i < width; i++)
            pixels[i] = (0.25f, 0.5f, 1.0f);
        for (int i = width; i < width * height; i++)
            pixels[i] = (8.0f, 0.25f, 0.0f);

        byte[] hdrBytes = BuildSyntheticRadianceHdr(width, height, pixels);

        using var stream = new MemoryStream(hdrBytes);
        ImagePixelsFloat img = ImageFile.LoadFloat(stream, ".hdr");

        Assert.Equal(width, img.Width);
        Assert.Equal(height, img.Height);
        Assert.Equal(width * height * 4, img.Rgba.Length);

        // Pixel (0,0): R=4.0, G=2.0, B=0.5, A=1.0
        Assert.InRange(img.Rgba[0], 3.8f, 4.2f);
        Assert.InRange(img.Rgba[1], 1.9f, 2.1f);
        Assert.InRange(img.Rgba[2], 0.45f, 0.55f);
        Assert.Equal(1.0f, img.Rgba[3], precision: 3);

        // Pixel (0,1) on row 1: R=8.0, G=0.25, B=0.0, A=1.0
        int row1Start = width * 4;
        Assert.InRange(img.Rgba[row1Start], 7.5f, 8.5f);
        Assert.InRange(img.Rgba[row1Start + 1], 0.20f, 0.30f);
        Assert.Equal(1.0f, img.Rgba[row1Start + 3], precision: 3);

        // Fallback ImageFile.Load should tone-map without crashing
        stream.Position = 0;
        ImagePixels ldr = ImageFile.Load(stream);
        Assert.Equal(width, ldr.Width);
        Assert.Equal(height, ldr.Height);
        Assert.True(ldr.Pixels[0] > 200); // Reinhard(4.0) = 0.8 => sRGB ~231
        Assert.Equal(0, ldr.Pixels[4]);   // black pixel stays 0
        Assert.Equal(255, ldr.Pixels[3]); // alpha = 1.0 => 255
    }

    [Theory]
    [InlineData(0, 1)] // NONE + HALF
    [InlineData(0, 2)] // NONE + FLOAT
    [InlineData(1, 1)] // RLE + HALF
    [InlineData(2, 2)] // ZIPS + FLOAT
    [InlineData(3, 1)] // ZIP + HALF
    [InlineData(3, 2)] // ZIP + FLOAT
    public void ImageFile_LoadFloat_ReadsSyntheticOpenExr_AllModes(byte compression, int pixelType)
    {
        const int width = 4;
        const int height = 3;
        bool includeAlpha = pixelType == 2; // test default A=1.0 for HALF (RGB) and explicit A for FLOAT (RGBA)

        var expected = new float[width * height * 4];
        for (int y = 0; y < height; y++)
        {
            for (int x = 0; x < width; x++)
            {
                int i = (y * width + x) * 4;
                expected[i] = (x + 1) * 1.25f;         // > 1.0 EDR red
                expected[i + 1] = y * 0.5f;            // green ramp
                expected[i + 2] = (x + y) * 0.25f;     // blue ramp
                expected[i + 3] = includeAlpha ? 0.75f : 1.0f;
            }
        }

        byte[] exrBytes = BuildSyntheticExr(width, height, expected, compression, pixelType, includeAlpha);
        using var stream = new MemoryStream(exrBytes);
        ImagePixelsFloat img = ImageFile.LoadFloat(stream, ".exr");

        Assert.Equal(width, img.Width);
        Assert.Equal(height, img.Height);
        Assert.Equal(expected.Length, img.Rgba.Length);

        float tolerance = pixelType == 1 ? 0.01f : 0.0001f;
        for (int i = 0; i < expected.Length; i++)
            Assert.InRange(img.Rgba[i], expected[i] - tolerance, expected[i] + tolerance);

        // Fallback ImageFile.Load detects EXR magic and tone-maps cleanly without crashing
        stream.Position = 0;
        ImagePixels ldr = ImageFile.Load(stream);
        Assert.Equal(width, ldr.Width);
        Assert.Equal(height, ldr.Height);
        Assert.Equal(width * height * 4, ldr.Pixels.Length);
        Assert.True(ldr.Pixels[0] > 180);
    }

    /* 5. PostTarget.Precise & PreferHdrTargets toggle */

    [Fact]
    public void PostTarget_PreferHdrTargets_PromotesSmoothWithoutAffectingSdrDefault()
    {
        bool previous = PostTarget.PreferHdrTargets;
        try
        {
            PostTarget.PreferHdrTargets = false;
            Assert.Equal(PixelFormat.Rgba8, PostTarget.Smooth.Format);
            Assert.True(PostTarget.Smooth.Smooth);
            Assert.Equal(PixelFormat.Rgba8, PostTarget.SmoothNearest.Format);
            Assert.False(PostTarget.SmoothNearest.Smooth);
            Assert.Equal(PixelFormat.Rgba16F, PostTarget.Precise.Format);
            Assert.True(PostTarget.Precise.Smooth);

            PostTarget.PreferHdrTargets = true;
            Assert.Equal(PixelFormat.Rgba16F, PostTarget.Smooth.Format);
            Assert.True(PostTarget.Smooth.Smooth);
            Assert.Equal(PixelFormat.Rgba16F, PostTarget.SmoothNearest.Format);
            Assert.False(PostTarget.SmoothNearest.Smooth);
            Assert.Equal(PixelFormat.Rgba16F, PostTarget.Precise.Format);
        }
        finally
        {
            PostTarget.PreferHdrTargets = previous;
        }
    }

    /* 6. Wave 2A: Mac EDR DisplayColorInfo, 64-byte SpriteItem HDR gain, PostLayer linearization, UIGlassPass & UIHdr */

    [Fact]
    public void MacColorInfo_HandlesSdrDefaultActiveXdrHeadroomAndNonFiniteValues()
    {
        DisplayColorInfo sdr = DesktopWindow.ComputeMacColorInfo(hdr: false, currentHeadroom: 1.0f, maxHeadroom: 1.0f);
        Assert.False(sdr.IsHdrActive);
        Assert.Equal(1.0f, sdr.EffectiveHeadroom);
        Assert.Equal(DisplayColorGamut.Srgb, sdr.Gamut);
        Assert.Equal(100.0f, sdr.SdrWhiteNits);

        DisplayColorInfo xdr = DesktopWindow.ComputeMacColorInfo(hdr: true, currentHeadroom: 2.8f, maxHeadroom: 4.5f, sdrWhiteNits: 100.0f);
        Assert.True(xdr.IsHdrActive);
        Assert.Equal(2.8f, xdr.CurrentHeadroom, precision: 3);
        Assert.Equal(4.5f, xdr.MaxPotentialHeadroom, precision: 3);
        Assert.Equal(2.8f, xdr.EffectiveHeadroom, precision: 3);
        Assert.Equal(DisplayColorGamut.ExtendedLinearSrgb, xdr.Gamut);

        DisplayColorInfo nan = DesktopWindow.ComputeMacColorInfo(hdr: true, currentHeadroom: float.NaN, maxHeadroom: float.PositiveInfinity, sdrWhiteNits: -5.0f);
        Assert.False(nan.IsHdrActive);
        Assert.Equal(1.0f, nan.EffectiveHeadroom);
        Assert.Equal(100.0f, nan.SdrWhiteNits);
    }

    [Fact]
    public void SpriteItem_Remains64Bytes_AndPacksSdrBitIdenticalAndHdrGainRoundTrip()
    {
        Assert.Equal(64, Unsafe.SizeOf<SpriteItem>());
        Assert.Equal(64, Marshal.SizeOf<SpriteItem>());

        // SDR fast path: zero HDR flags and exact bit-identical packing
        Vector4 sdrColor = new(0.25f, 0.5f, 1.0f, 0.75f);
        uint packedSdr = SpriteItem.PackColor(sdrColor, out uint sdrFlags);
        Assert.Equal(0u, sdrFlags);
        Assert.Equal(SpriteItem.PackColor(sdrColor), packedSdr);
        Assert.Equal(1.0f, SpriteItem.HdrGainOf(sdrFlags));
        Vector4 unpackedSdr = SpriteItem.UnpackColor(packedSdr, sdrFlags);
        Assert.InRange(MathF.Abs(unpackedSdr.X - sdrColor.X), 0.0f, 0.01f);
        Assert.InRange(MathF.Abs(unpackedSdr.Y - sdrColor.Y), 0.0f, 0.01f);
        Assert.InRange(MathF.Abs(unpackedSdr.Z - sdrColor.Z), 0.0f, 0.01f);
        Assert.InRange(MathF.Abs(unpackedSdr.W - sdrColor.W), 0.0f, 0.01f);

        // HDR emissives across the discrete gain ladder
        Vector4[] hdrSamples =
        [
            new(1.35f, 0.45f, 0.15f, 1.0f),
            new(2.0f, 0.8f, 0.2f, 0.9f),
            new(3.8f, 1.9f, 0.5f, 1.0f),
            new(12.0f, 4.0f, 0.0f, 0.6f),
        ];

        foreach (Vector4 sample in hdrSamples)
        {
            uint packed = SpriteItem.PackColor(sample, out uint flags);
            Assert.NotEqual(0u, flags & SpriteItem.HdrGainMask);
            Assert.True(SpriteItem.HdrGainOf(flags) >= MathF.Max(sample.X, MathF.Max(sample.Y, sample.Z)));

            Vector4 roundTrip = SpriteItem.UnpackColor(packed, flags);
            float tol = SpriteItem.HdrGainOf(flags) / 255.0f + 0.01f;
            Assert.InRange(MathF.Abs(roundTrip.X - sample.X), 0.0f, tol);
            Assert.InRange(MathF.Abs(roundTrip.Y - sample.Y), 0.0f, tol);
            Assert.InRange(MathF.Abs(roundTrip.Z - sample.Z), 0.0f, tol);
            Assert.InRange(MathF.Abs(roundTrip.W - sample.W), 0.0f, 0.01f);
        }

        // SpriteItem.Blend preserves HDR brightness across interpolation
        SpriteItem a = new() { Color = SpriteItem.PackColor(new Vector4(0.5f, 0.25f, 0.0f, 1.0f), out uint fa), Flags = fa };
        SpriteItem b = new() { Color = SpriteItem.PackColor(new Vector4(2.5f, 0.75f, 0.0f, 1.0f), out uint fb), Flags = fb };
        SpriteItem mid = SpriteItem.Blend(a, b, 0.5f);
        Vector4 midColor = SpriteItem.UnpackColor(mid.Color, mid.Flags);
        Assert.InRange(midColor.X, 1.4f, 1.6f);
        Assert.InRange(midColor.Y, 0.45f, 0.55f);
        Assert.Equal(1.0f, midColor.W, precision: 2);
    }

    [Fact]
    public void PostLayer_And_UIGlassPass_PromoteHdrTargetsAndLinearizeOnlyExtendedSrgbLinearSwapchain()
    {
        Assert.Equal(PixelFormat.Rgba8, PostLayer.LayerDefinition(preferHdrTargets: false, isHdrSwapchain: false).Format);
        Assert.Equal(PixelFormat.Rgba16F, PostLayer.LayerDefinition(preferHdrTargets: true, isHdrSwapchain: false).Format);
        Assert.Equal(PixelFormat.Rgba16F, PostLayer.LayerDefinition(preferHdrTargets: false, isHdrSwapchain: true).Format);

        Assert.Equal(SwapchainColorSpace.ExtendedSrgbLinear, GraphicsDevice.MapColorSpace(ColorSpaceKHR.SpaceExtendedSrgbLinearExt));
        Assert.Equal(SwapchainColorSpace.SrgbNonlinear, GraphicsDevice.MapColorSpace(ColorSpaceKHR.SpaceSrgbNonlinearKhr));
        Assert.Equal(SwapchainColorSpace.Hdr10St2084, GraphicsDevice.MapColorSpace(ColorSpaceKHR.SpaceHdr10ST2084Ext));
        Assert.Equal(SwapchainColorSpace.DisplayP3Nonlinear, GraphicsDevice.MapColorSpace(ColorSpaceKHR.SpaceDisplayP3NonlinearExt));

        Assert.True(PostLayer.ShouldLinearizeOutput(hasRendererTarget: false, SwapchainColorSpace.ExtendedSrgbLinear));
        Assert.False(PostLayer.ShouldLinearizeOutput(hasRendererTarget: false, SwapchainColorSpace.SrgbNonlinear));
        Assert.False(PostLayer.ShouldLinearizeOutput(hasRendererTarget: true, SwapchainColorSpace.ExtendedSrgbLinear));

        Assert.Equal(PixelFormat.Rgba8, UIGlassPass.CaptureTargetDefinition(preferHdrTargets: false, isHdrSwapchain: false).Format);
        Assert.Equal(PixelFormat.Rgba16F, UIGlassPass.CaptureTargetDefinition(preferHdrTargets: true, isHdrSwapchain: false).Format);
        Assert.Equal(PixelFormat.Rgba16F, UIGlassPass.CaptureTargetDefinition(preferHdrTargets: false, isHdrSwapchain: true).Format);
        Assert.Equal(128, Unsafe.SizeOf<UIGlassPass.GlassParams>());
    }

    [Fact]
    public void UIHdr_GatesOpticalEmissiveBoostByPreferHdrDisplayHeadroomAndPowerSaver()
    {
        bool origPrefer = WindowManager.PreferHdr;
        DisplayColorInfo origColor = WindowManager.DisplayColor;
        try
        {
            using var acPower = PlatformPower.UseForTesting(new FakePower(isOnBattery: false, isLowPowerMode: false));

            WindowManager.PreferHdr = false;
            WindowManager.PublishDisplayColor(new DisplayColorInfo(true, 3.0f, 4.0f, 200.0f, DisplayColorGamut.ExtendedLinearSrgb));
            Assert.Equal(1.0f, UIHdr.EffectiveHeadroom);
            Assert.Equal(1.0f, UIHdr.EmissiveBoost(1.25f, 2.0f));

            WindowManager.PreferHdr = true;
            Assert.Equal(3.0f, UIHdr.EffectiveHeadroom, precision: 3);
            Assert.Equal(2.0f, UIHdr.EmissiveBoost(1.25f, 2.0f), precision: 3);

            Vector4 boosted = UIHdr.BoostRgb(new Vector4(0.5f, 0.25f, 0.1f, 0.8f), 2.0f);
            Assert.Equal(new Vector4(1.0f, 0.5f, 0.2f, 0.8f), boosted);

            // Low-power / battery immediately disables HDR emissive boost
            using (PlatformPower.UseForTesting(new FakePower(isOnBattery: true, isLowPowerMode: false)))
            {
                Assert.Equal(1.0f, UIHdr.EffectiveHeadroom);
                Assert.Equal(1.0f, UIHdr.EmissiveBoost(1.25f, 2.0f));
            }
        }
        finally
        {
            WindowManager.PreferHdr = origPrefer;
            WindowManager.PublishDisplayColor(origColor);
        }
    }

    private sealed class FakePower(bool isOnBattery, bool isLowPowerMode) : IPlatformPower
    {
        public bool IsOnBattery => isOnBattery;
        public bool IsLowPowerMode => isLowPowerMode;
        public event Action? Changed { add { } remove { } }
    }

    /* Synthetic HDR / EXR test builders */

    private static byte[] BuildSyntheticRadianceHdr(int width, int height, (float R, float G, float B)[] pixels)
    {
        using var ms = new MemoryStream();
        byte[] header = Encoding.ASCII.GetBytes($"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y {height} +X {width}\n");
        ms.Write(header);

        // Uncompressed RGBE scanlines (width < 8 avoids RLE scanline marker)
        foreach (var (r, g, b) in pixels)
        {
            float max = MathF.Max(r, MathF.Max(g, b));
            if (max < 1e-32f)
            {
                ms.Write([0, 0, 0, 0]);
            }
            else
            {
                int exp = (int)MathF.Floor(MathF.Log2(max)) + 1;
                float scale = MathF.ScaleB(1.0f, -exp) * 256.0f;
                ms.WriteByte((byte)Math.Clamp((int)(r * scale), 0, 255));
                ms.WriteByte((byte)Math.Clamp((int)(g * scale), 0, 255));
                ms.WriteByte((byte)Math.Clamp((int)(b * scale), 0, 255));
                ms.WriteByte((byte)(exp + 128));
            }
        }

        return ms.ToArray();
    }

    private static byte[] BuildSyntheticExr(int width, int height, float[] rgba, byte compression, int pixelType, bool includeAlpha)
    {
        // EXR channels are stored alphabetically: (A), B, G, R
        string[] channelNames = includeAlpha ? ["A", "B", "G", "R"] : ["B", "G", "R"];
        int[] channelSlots = includeAlpha ? [3, 2, 1, 0] : [2, 1, 0];
        int bytesPerSample = pixelType == 1 ? 2 : 4;

        using var ms = new MemoryStream();
        using var bw = new BinaryWriter(ms, Encoding.UTF8, leaveOpen: true);

        // Magic + Version 2 scanline
        bw.Write(OpenExrReader.MAGIC);
        bw.Write(2u);

        // Attribute: channels (chlist)
        using (var chMs = new MemoryStream())
        using (var chBw = new BinaryWriter(chMs, Encoding.UTF8, leaveOpen: true))
        {
            foreach (string name in channelNames)
            {
                chBw.Write(Encoding.ASCII.GetBytes(name));
                chBw.Write((byte)0);
                chBw.Write(pixelType);
                chBw.Write((byte)0);
                chBw.Write((byte)0);
                chBw.Write((byte)0);
                chBw.Write((byte)0);
                chBw.Write(1); // xSampling
                chBw.Write(1); // ySampling
            }
            chBw.Write((byte)0); // end of chlist
            WriteExrAttribute(bw, "channels", "chlist", chMs.ToArray());
        }

        // Attribute: compression
        WriteExrAttribute(bw, "compression", "compression", [compression]);

        // Attribute: dataWindow (box2i)
        var box = new byte[16];
        BinaryPrimitives.WriteInt32LittleEndian(box.AsSpan(0, 4), 0);
        BinaryPrimitives.WriteInt32LittleEndian(box.AsSpan(4, 4), 0);
        BinaryPrimitives.WriteInt32LittleEndian(box.AsSpan(8, 4), width - 1);
        BinaryPrimitives.WriteInt32LittleEndian(box.AsSpan(12, 4), height - 1);
        WriteExrAttribute(bw, "dataWindow", "box2i", box);

        // Attribute: lineOrder (INCREASING_Y = 0)
        WriteExrAttribute(bw, "lineOrder", "lineOrder", [0]);

        // End of header
        bw.Write((byte)0);

        int linesPerBlock = compression == 3 ? 16 : 1;
        int chunkCount = (height + linesPerBlock - 1) / linesPerBlock;
        long offsetTablePos = ms.Position;
        for (int i = 0; i < chunkCount; i++)
            bw.Write(0UL);

        var chunkOffsets = new ulong[chunkCount];
        for (int c = 0; c < chunkCount; c++)
        {
            chunkOffsets[c] = (ulong)ms.Position;
            int blockY = c * linesPerBlock;
            int linesInBlock = Math.Min(linesPerBlock, height - blockY);
            byte[] rawBlock = EncodeExrRawBlock(width, blockY, linesInBlock, rgba, channelSlots, pixelType, bytesPerSample);

            byte[] payload = compression switch
            {
                0 => rawBlock,
                1 => EncodeExrRle(ApplyExrInterleaveAndPredictor(rawBlock)),
                2 or 3 => EncodeExrZlib(ApplyExrInterleaveAndPredictor(rawBlock)),
                _ => throw new ArgumentOutOfRangeException(nameof(compression))
            };

            bw.Write(blockY);
            bw.Write(payload.Length);
            bw.Write(payload);
        }

        ms.Position = offsetTablePos;
        foreach (ulong offset in chunkOffsets)
            bw.Write(offset);

        return ms.ToArray();
    }

    private static void WriteExrAttribute(BinaryWriter bw, string name, string type, byte[] value)
    {
        bw.Write(Encoding.ASCII.GetBytes(name));
        bw.Write((byte)0);
        bw.Write(Encoding.ASCII.GetBytes(type));
        bw.Write((byte)0);
        bw.Write(value.Length);
        bw.Write(value);
    }

    private static byte[] EncodeExrRawBlock(int width, int startY, int linesInBlock, float[] rgba, int[] channelSlots, int pixelType, int bytesPerSample)
    {
        var raw = new byte[linesInBlock * width * channelSlots.Length * bytesPerSample];
        int cursor = 0;
        for (int ly = 0; ly < linesInBlock; ly++)
        {
            int y = startY + ly;
            for (int ci = 0; ci < channelSlots.Length; ci++)
            {
                int slot = channelSlots[ci];
                for (int x = 0; x < width; x++)
                {
                    float v = rgba[(y * width + x) * 4 + slot];
                    if (pixelType == 1)
                    {
                        ushort bits = BitConverter.HalfToUInt16Bits((Half)v);
                        BinaryPrimitives.WriteUInt16LittleEndian(raw.AsSpan(cursor, 2), bits);
                        cursor += 2;
                    }
                    else
                    {
                        BinaryPrimitives.WriteSingleLittleEndian(raw.AsSpan(cursor, 4), v);
                        cursor += 4;
                    }
                }
            }
        }
        return raw;
    }

    private static byte[] ApplyExrInterleaveAndPredictor(byte[] raw)
    {
        int len = raw.Length;
        var tmp = new byte[len];
        int t1 = 0;
        int t2 = (len + 1) / 2;
        int s = 0;
        while (s < len)
        {
            tmp[t1++] = raw[s++];
            if (s < len)
                tmp[t2++] = raw[s++];
        }

        // Predictor (OpenEXR ImfZip.cpp forward pass)
        byte prev = tmp[0];
        for (int i = 1; i < len; i++)
        {
            byte cur = tmp[i];
            tmp[i] = (byte)(cur - prev + 128);
            prev = cur;
        }

        return tmp;
    }

    private static byte[] EncodeExrZlib(byte[] data)
    {
        using var ms = new MemoryStream();
        using (var zlib = new ZLibStream(ms, CompressionLevel.Fastest, leaveOpen: true))
            zlib.Write(data);
        return ms.ToArray();
    }

    private static byte[] EncodeExrRle(byte[] data)
    {
        using var ms = new MemoryStream();
        int i = 0;
        while (i < data.Length)
        {
            int run = 1;
            while (i + run < data.Length && run < 128 && data[i + run] == data[i])
                run++;

            if (run >= 3)
            {
                ms.WriteByte((byte)(run - 1));
                ms.WriteByte(data[i]);
                i += run;
            }
            else
            {
                int litStart = i;
                int litLen = 0;
                while (i < data.Length && litLen < 127)
                {
                    if (i + 2 < data.Length && data[i] == data[i + 1] && data[i] == data[i + 2])
                        break;
                    i++;
                    litLen++;
                }

                ms.WriteByte((byte)(sbyte)(-litLen));
                ms.Write(data, litStart, litLen);
            }
        }

        return ms.ToArray();
    }
}
