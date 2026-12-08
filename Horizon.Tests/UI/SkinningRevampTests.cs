using System.Numerics;

using Horizon.HIDL.Runtime;
using Horizon.Rendering.Spriting;
using Horizon.UI;
using Horizon.UI.Components;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.Tests.UI;

[Collection("UI focus restoration")]
public sealed class SkinningRevampTests : IDisposable
{
    private static readonly UIFont Font = new(
        Path.Combine(AppContext.BaseDirectory, "Assets", "fonts", "cascadia_mono"),
        "cascadia_mono.ttf");

    private readonly List<string> tempDirs = [];

    public void Dispose()
    {
        foreach (string dir in tempDirs)
        {
            try
            {
                if (Directory.Exists(dir))
                    Directory.Delete(dir, recursive: true);
            }
            catch
            {
            }
        }
    }

    private static UISkin MakeSkin(bool dark)
    {
        var palette = new UIPalette
        {
            Text = dark ? new(0.91f, 0.92f, 0.94f, 1.0f) : new(0.11f, 0.13f, 0.18f, 1.0f),
            Panel = dark ? new(0.094f, 0.098f, 0.125f, 1.0f) : new(0.93f, 0.94f, 0.955f, 1.0f),
            Field = dark ? new(0.06f, 0.065f, 0.085f, 1.0f) : new(1.0f, 1.0f, 1.0f, 1.0f),
            Control = dark ? new(0.18f, 0.20f, 0.24f, 1.0f) : new(0.84f, 0.86f, 0.90f, 1.0f),
            ControlText = dark ? new(0.95f, 0.96f, 0.98f, 1.0f) : new(0.09f, 0.11f, 0.16f, 1.0f),
            Accent = dark ? new(0.32f, 0.63f, 1.0f, 1.0f) : new(0.14f, 0.42f, 0.90f, 1.0f),
            Border = dark ? new(1.0f, 1.0f, 1.0f, 0.10f) : new(0.0f, 0.0f, 0.0f, 0.14f),
            Hover = dark ? new(1.0f, 1.0f, 1.0f, 0.08f) : new(0.0f, 0.0f, 0.0f, 0.08f)
        };
        palette.Derive(new Dictionary<string, Vector4>
        {
            ["text_color"] = palette.Text,
            ["surface"] = palette.Panel,
            ["background"] = palette.Field,
            ["accent_color"] = palette.Accent
        });

        var skin = new UISkin(Font)
        {
            CornerRadius = 6.0f,
            PopupRadius = 12.0f,
            RowHeight = 28.0f,
            Spacing = 10.0f
        };
        skin.Palette.Text = palette.Text;
        skin.Palette.ControlText = palette.ControlText;
        skin.Palette.Panel = palette.Panel;
        skin.Palette.Field = palette.Field;
        skin.Palette.Control = palette.Control;
        skin.Palette.Border = palette.Border;
        skin.Palette.Hover = palette.Hover;
        skin.Palette.Accent = palette.Accent;
        skin.Palette.Highlight = palette.Highlight;
        skin.Palette.Selection = palette.Selection;
        skin.Palette.Link = palette.Link;
        skin.Palette.DimText = palette.DimText;
        skin.Palette.Error = palette.Error;
        skin.Palette.Warning = palette.Warning;
        skin.Palette.Success = palette.Success;
        skin.Palette.Info = palette.Info;
        return skin;
    }

    [Fact]
    public void UISkinTokens_resolves_surfaces_inks_tones_and_density_metrics_with_WCAG_AA_contrast()
    {
        foreach (bool dark in new[] { true, false })
        {
            UISkin skin = MakeSkin(dark);
            Assert.Equal(dark, skin.Tokens.IsDark);
            Assert.Equal(!dark, skin.Tokens.IsLight);

            UISurfaceRecipe panel = skin.Tokens.ResolveSurface(UISurfaceRole.Panel);
            UISurfaceRecipe card = skin.Tokens.ResolveSurface(UISurfaceRole.Card);
            UISurfaceRecipe raised = skin.Tokens.ResolveSurface(UISurfaceRole.Raised);
            Assert.NotEqual(panel.Fill, card.Fill);
            Assert.NotEqual(panel.Fill, raised.Fill);
            Assert.True(card.Border.W > 0.0f && card.BorderWidth > 0.0f);

            foreach (UISurfaceRecipe surface in new[] { panel, card, raised })
            {
                Vector4 ground = surface.Fill with { W = 1.0f };
                foreach (UIInkRole inkRole in new[] { UIInkRole.Primary, UIInkRole.Secondary, UIInkRole.Muted, UIInkRole.Danger, UIInkRole.Warning, UIInkRole.Success, UIInkRole.Info })
                {
                    Vector4 ink = skin.Tokens.ResolveInk(inkRole);
                    float ratio = UIPalette.Contrast(ink, ground);
                    Assert.True(ratio >= UIPalette.READS, $"{(dark ? "Dark" : "Light")} {inkRole} on {surface.Fill} contrast {ratio:F2} < 4.5");
                }
            }

            UIToneRecipe tintedSuccess = skin.Tokens.ResolveTone(UITone.Success, tinted: true);
            UIToneRecipe tintedHover = skin.Tokens.ResolveTone(UITone.Success, tinted: true, hovered: true);
            UIToneRecipe tintedDisabled = skin.Tokens.ResolveTone(UITone.Success, tinted: true, disabled: true);
            Assert.True(tintedHover.Fill.W > tintedSuccess.Fill.W);
            Assert.Equal(Vector4.Zero, tintedDisabled.Fill);
            Assert.Equal(skin.SuccessColor, tintedSuccess.Icon);
        }

        UISkin metricSkin = MakeSkin(dark: true);
        metricSkin.Tokens.Density = UIDensity.Compact;
        UISkinMetrics compact = metricSkin.Tokens.Metrics;
        metricSkin.Tokens.Density = UIDensity.Standard;
        UISkinMetrics standard = metricSkin.Tokens.Metrics;
        metricSkin.Tokens.Density = UIDensity.Comfortable;
        UISkinMetrics comfortable = metricSkin.Tokens.Metrics;

        Assert.True(compact.SpaceMd < standard.SpaceMd);
        Assert.True(standard.SpaceMd < comfortable.SpaceMd);
        Assert.True(compact.RowHeight < standard.RowHeight);
        Assert.True(standard.RowHeight < comfortable.RowHeight);
        Assert.Equal(0.85f, MakeSkin(true).WithOverrides(o => o.Density = UIDensity.Compact).Tokens.DensityScale);
    }

    private sealed class SkinSpyComponent : UIComponent
    {
        public int Calls { get; private set; }
        public UISkin? LastSkin { get; private set; }

        protected override void OnSkinChanged(UISkin skin)
        {
            Calls++;
            LastSkin = skin;
        }
    }

    [Fact]
    public void UIModule_SkinChanged_and_OnSkinChanged_propagate_through_nested_component_tree()
    {
        var compositor = new UICompositor(new Horizon.Engine.Camera2D(new Vector2(800, 600)));
        var module = compositor.CreateModule();

        var outer = new Panel();
        var innerSpy = new SkinSpyComponent();
        outer.Add(innerSpy);
        module.AddComponent(outer);

        int moduleEvents = 0;
        UISkin? eventSkin = null;
        module.SkinChanged += s =>
        {
            moduleEvents++;
            eventSkin = s;
        };

        UISkin dark = MakeSkin(dark: true);
        UISkin light = MakeSkin(dark: false);

        module.Skin = dark;
        Assert.Equal(1, moduleEvents);
        Assert.Same(dark, eventSkin);
        Assert.Equal(1, innerSpy.Calls);
        Assert.Same(dark, innerSpy.LastSkin);

        // Assigning the same instance does not fire redundantly.
        module.Skin = dark;
        Assert.Equal(1, moduleEvents);
        Assert.Equal(1, innerSpy.Calls);

        // Swapping live notifies both module event and nested child OnSkinChanged.
        module.Skin = light;
        Assert.Equal(2, moduleEvents);
        Assert.Same(light, eventSkin);
        Assert.Equal(2, innerSpy.Calls);
        Assert.Same(light, innerSpy.LastSkin);
    }

    [Fact]
    public void Panel_SurfaceRole_and_Label_InkRole_repaint_immediately_on_Dark_to_Light_swap()
    {
        UISkin dark = MakeSkin(dark: true);
        UISkin light = MakeSkin(dark: false);

        var card = new Panel
        {
            SurfaceRole = UISurfaceRole.Card,
            Size = new Vector2(220.0f, 80.0f)
        };
        var title = new Label("Live Token")
        {
            InkRole = UIInkRole.Primary,
            Size = new Vector2(200.0f, 30.0f)
        };
        card.Add(title);

        card.MeasureTree(dark);
        card.ArrangeTree(new UIRect(Vector2.Zero, new Vector2(220.0f, 80.0f)));

        var darkList = new UIDrawList();
        darkList.Begin(dark, dt: 1.0f / 60.0f, clock: 1.0f);
        card.PaintTree(darkList);
        darkList.End();

        Assert.Contains(darkList.Items.ToArray(), item => item.Color == SpriteItem.PackColor(dark.Tokens.ResolveSurface(UISurfaceRole.Card).Fill));
        Assert.Contains(darkList.Items.ToArray(), item => item.Color == SpriteItem.PackColor(dark.Tokens.ResolveInk(UIInkRole.Primary)));

        var lightList = new UIDrawList();
        lightList.Begin(light, dt: 1.0f / 60.0f, clock: 2.0f);
        card.PaintTree(lightList);
        lightList.End();

        Assert.Contains(lightList.Items.ToArray(), item => item.Color == SpriteItem.PackColor(light.Tokens.ResolveSurface(UISurfaceRole.Card).Fill));
        Assert.Contains(lightList.Items.ToArray(), item => item.Color == SpriteItem.PackColor(light.Tokens.ResolveInk(UIInkRole.Primary)));
        Assert.DoesNotContain(lightList.Items.ToArray(), item => item.Color == SpriteItem.PackColor(dark.Tokens.ResolveSurface(UISurfaceRole.Card).Fill));
    }

    [Fact]
    public void UISkin_WithOverrides_shares_Font_and_Atlas_and_applies_custom_tokens()
    {
        UISkin baseSkin = MakeSkin(dark: true);
        Vector4 emerald = new(0.15f, 0.85f, 0.55f, 1.0f);
        Vector4 customCardFill = new(0.20f, 0.24f, 0.30f, 1.0f);
        Vector4 customMutedInk = new(0.60f, 0.72f, 0.82f, 1.0f);

        UISkin custom = baseSkin.WithOverrides(o =>
        {
            o.Accent = emerald;
            o.Density = UIDensity.Compact;
            o.CornerRadius = 10.0f;
            o.SetSurface(UISurfaceRole.Card, new UISurfaceRecipe(customCardFill, emerald, 10.0f, 1.5f));
            o.SetInk(UIInkRole.Muted, customMutedInk);
        });

        Assert.Same(baseSkin.Font, custom.Font);
        Assert.Same(baseSkin.Atlas, custom.Atlas);
        Assert.Equal(emerald, custom.AccentColor);
        Assert.Equal(UIDensity.Compact, custom.Tokens.Density);
        Assert.Equal(10.0f, custom.CornerRadius);
        Assert.Equal(customCardFill, custom.Tokens.ResolveSurface(UISurfaceRole.Card).Fill);
        Assert.Equal(customMutedInk, custom.Tokens.ResolveInk(UIInkRole.Muted));

        // Base skin stays untouched.
        Assert.NotEqual(emerald, baseSkin.AccentColor);
        Assert.Equal(UIDensity.Standard, baseSkin.Tokens.Density);

        // Disposing overridden child skin does not tear down parent's atlas/texture lifetime.
        custom.Dispose();
    }

    [Fact]
    public void HIDL_surface_role_ink_role_and_theme_density_metrics_parse_cleanly()
    {
        var panel = new Panel();
        panel.ApplyScript(new ObjectValue(new Dictionary<string, IRuntimeValue>
        {
            ["surface_role"] = new StringValue("card")
        }));
        Assert.Equal(UISurfaceRole.Card, panel.SurfaceRole);

        var label = new Label();
        label.ApplyScript(new ObjectValue(new Dictionary<string, IRuntimeValue>
        {
            ["ink_role"] = new StringValue("warning")
        }));
        Assert.Equal(UIInkRole.Warning, label.InkRole);

        string dir = Path.Combine(Path.GetTempPath(), $"horizon-skin-revamp-{Guid.NewGuid():N}") + Path.DirectorySeparatorChar;
        Directory.CreateDirectory(dir);
        tempDirs.Add(dir);

        File.WriteAllText(Path.Combine(dir, "skin.hor"), """
        let skin = {
            title: "TestSkin",
            text_color: vec(0.92, 0.93, 0.96, 1.0),
            panel_color: vec(0.10, 0.11, 0.14, 1.0),
            accent_color: vec(0.32, 0.63, 1.0, 1.0),
            density: "compact",
            metrics: {
                space_md: 7,
                toolbar_height: 30,
                border_width: 1.5
            },
            themes: {
                roomy: {
                    density: "comfortable",
                    metrics: {
                        space_md: 14,
                        toolbar_height: 40,
                        border_width: 2.0
                    }
                }
            }
        };
        """);

        UISkin baseLoaded = MakeSkin(dark: true);
        UISkin.LoadHeadlessTheme(dir, "skin.hor", null, baseLoaded);
        Assert.Equal(UIDensity.Compact, baseLoaded.Tokens.Density);
        Assert.Equal(7.0f, baseLoaded.Tokens.Metrics.SpaceMd);
        Assert.Equal(30.0f, baseLoaded.Tokens.Metrics.ToolbarHeight);
        Assert.Equal(1.5f, baseLoaded.Tokens.Metrics.BorderWidth);

        UISkin roomyLoaded = MakeSkin(dark: true);
        UISkin.LoadHeadlessTheme(dir, "skin.hor", "roomy", roomyLoaded);
        Assert.Equal(UIDensity.Comfortable, roomyLoaded.Tokens.Density);
        Assert.Equal(14.0f, roomyLoaded.Tokens.Metrics.SpaceMd);
        Assert.Equal(40.0f, roomyLoaded.Tokens.Metrics.ToolbarHeight);
        Assert.Equal(2.0f, roomyLoaded.Tokens.Metrics.BorderWidth);
    }
}
