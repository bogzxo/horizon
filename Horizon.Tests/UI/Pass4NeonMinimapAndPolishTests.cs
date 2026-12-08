using System.Diagnostics;
using System.Numerics;

using Horizon.Engine;
using Horizon.Rendering.Spriting;
using Horizon.UI;
using Horizon.UI.Components;
using Horizon.UI.Drawing;
using Horizon.UI.Scripting;
using Horizon.UI.Skinning;

namespace Horizon.Tests.UI;

/// <summary>
/// Regression tests for Pass 4 Neon fixes: minimap pending-span cache safety, semantic span overlay,
/// multi-token expression splitting, cross-line cache isolation, right-anchored <see cref="UIInBetween"/>
/// stability under <see cref="UIDrawList.LayoutMoves"/>, flat selected <see cref="Button"/> fill de-duplication,
/// and retained fluid glass <c>uPointer</c> invalidation.
/// </summary>
[Collection("UI focus restoration")]
public sealed class Pass4NeonMinimapAndPolishTests
{
    private static readonly UISkin Skin = new(new UIFont(Path.Combine(AppContext.BaseDirectory, "Assets", "fonts", "cascadia_mono"), "cascadia_mono.ttf"));
    private static readonly UIRect Screen = new(Vector2.Zero, new Vector2(900.0f, 600.0f));

    private static uint RgbOf(Vector4 colour) => SpriteItem.PackColor(colour) & 0x00FFFFFFu;

    private static UIDrawList Paint(UIComponent root, UIRect bounds, int tick, bool layoutMoves = false)
    {
        var list = new UIDrawList();
        root.MeasureTree(Skin);
        root.ArrangeTree(bounds);
        list.Begin(Skin, tick, 1.0f / 120.0f, tick / 120.0f);
        list.LayoutMoves = layoutMoves;
        root.PaintTree(list);
        list.End();
        return list;
    }

    private static List<SpriteItem> MinimapBarQuadsOnRow(UIDrawList list, CodeEditor code, int rowIndex)
    {
        float minimapLeft = code.CodeBounds.Max.X;
        float minimapRight = minimapLeft + 90.0f;
        float rowTop = code.MinimapRowTops[rowIndex];
        var result = new List<SpriteItem>();
        foreach (SpriteItem item in list.Items)
        {
            if (item.Origin.X < minimapLeft || item.Origin.X >= minimapRight)
                continue;
            if (item.AxisY.Y <= 0.0f || item.AxisY.Y > 4.0f)
                continue;
            float itemTop = item.Origin.Y + item.AxisY.Y;
            if (MathF.Abs(itemTop - rowTop) <= 0.5f)
                result.Add(item);
        }
        return result;
    }

    [Fact]
    public void Pending_tail_lines_beyond_colour_at_once_are_not_poisoned_and_update_minimap_when_colouring_completes()
    {
        // > COLOUR_AT_ONCE (96) lines so Recolour() leaves lines >= 96 as PendingLineSpans until background colouring finishes.
        string text = string.Join('\n', Enumerable.Range(0, 150).Select(i => $"let item_{i} = \"val_{i}\" + {i};"));
        var code = new CodeEditor(text)
        {
            Size = new Vector2(820.0f, 520.0f),
            Minimap = true,
        };

        // Single short update triggers synchronous Recolour() (lines 0..95 coloured, 96..149 PendingLineSpans)
        // before RECOLOUR_DELAY (0.05s) starts background colouring.
        code.UpdateTree(1.0f / 120.0f);
        UIDrawList beforeList = Paint(code, Screen, tick: 1);

        UISyntaxColors colors = CodeLanguages.ColorsFor(code.Highlighter, Skin.Palette);
        uint nameRgb = RgbOf(colors.Of(SyntaxKind.Name));
        uint keywordRgb = RgbOf(colors.Of(SyntaxKind.Keyword));
        uint textRgb = RgbOf(colors.Of(SyntaxKind.Text));
        uint numberRgb = RgbOf(colors.Of(SyntaxKind.Number));

        // Line 110 is in the pending tail on first paint -> rendered plain, not permanently poisoned.
        List<SpriteItem> pendingRowQuads = MinimapBarQuadsOnRow(beforeList, code, 110);
        Assert.NotEmpty(pendingRowQuads);
        Assert.All(pendingRowQuads, q => Assert.Equal(nameRgb, q.Color & 0x00FFFFFFu));

        int missesBeforeCompletion = code.MinimapCacheMisses;

        // Pump UpdateTree until background StartColouring()/TakeColouring() finishes line 110.
        var deadline = Stopwatch.StartNew();
        while (code.KindAt(110, 0) != SyntaxKind.Keyword && deadline.ElapsedMilliseconds < 5000)
        {
            code.UpdateTree(0.05f);
            Thread.Sleep(5);
        }
        Assert.Equal(SyntaxKind.Keyword, code.KindAt(110, 0));

        // Next paint must invalidate minimap cache automatically and emit real syntax colours for line 110.
        UIDrawList afterList = Paint(code, Screen, tick: 2);
        Assert.True(code.MinimapCacheMisses > missesBeforeCompletion, "TakeColouring() must invalidate the minimap cache.");

        List<SpriteItem> colouredRowQuads = MinimapBarQuadsOnRow(afterList, code, 110);
        HashSet<uint> rgbs = [.. colouredRowQuads.Select(q => q.Color & 0x00FFFFFFu)];
        Assert.Contains(keywordRgb, rgbs);
        Assert.Contains(textRgb, rgbs);
        Assert.Contains(numberRgb, rgbs);
    }

    [Fact]
    public void Semantic_spans_colour_minimap_segments_and_updates_invalidate_minimap_cache()
    {
        var code = new CodeEditor("target.SetValue(\"key\", 123);")
        {
            Size = new Vector2(820.0f, 320.0f),
            Minimap = true,
        };

        code.UpdateTree(1.0f / 60.0f);
        Paint(code, Screen, tick: 1);
        int missesAfterFirst = code.MinimapCacheMisses;

        // Steady paint hits cache.
        Paint(code, Screen, tick: 2);
        Assert.Equal(missesAfterFirst, code.MinimapCacheMisses);
        Assert.Equal(1, code.MinimapCacheHits);

        UISyntaxColors colors = CodeLanguages.ColorsFor(code.Highlighter, Skin.Palette);
        uint classRgb = RgbOf(colors.Of(SyntaxKind.Class));
        uint methodRgb = RgbOf(colors.Of(SyntaxKind.Method));
        Assert.NotEqual(RgbOf(colors.Of(SyntaxKind.Name)), classRgb);
        Assert.NotEqual(RgbOf(colors.Of(SyntaxKind.Name)), methodRgb);

        // Apply semantic spans for target (Class) and SetValue (Method).
        code.SemanticSpans =
        [
            new SemanticSpan(0, 0, 6, SyntaxKind.Class),
            new SemanticSpan(0, 7, 8, SyntaxKind.Method),
        ];

        UIDrawList withSemantics = Paint(code, Screen, tick: 3);
        Assert.Equal(missesAfterFirst + 1, code.MinimapCacheMisses);

        HashSet<uint> semanticRgbs = [.. MinimapBarQuadsOnRow(withSemantics, code, 0).Select(q => q.Color & 0x00FFFFFFu)];
        Assert.Contains(classRgb, semanticRgbs);
        Assert.Contains(methodRgb, semanticRgbs);

        // Clearing semantic spans invalidates the minimap cache and removes semantic colours.
        code.SemanticSpans = [];
        UIDrawList withoutSemantics = Paint(code, Screen, tick: 4);
        Assert.Equal(missesAfterFirst + 2, code.MinimapCacheMisses);

        HashSet<uint> clearedRgbs = [.. MinimapBarQuadsOnRow(withoutSemantics, code, 0).Select(q => q.Color & 0x00FFFFFFu)];
        Assert.DoesNotContain(classRgb, clearedRgbs);
    }

    private sealed class BlockCommentTestHighlighter : ICodeHighlighter
    {
        public string Name => "BlockCommentTest";

        public List<SyntaxSpan> ReadLine(string line, in CodeLineStart start) =>
            line.Length == 0 ? [] : [new SyntaxSpan(0, line.Length, start.State is not null ? SyntaxKind.Comment : SyntaxKind.Name)];

        public List<SyntaxSpan>[] Read(string code, int lineCount, CodeLineStart[]? starts = null, List<HidlSwatch>? swatches = null, List<HidlArt>? art = null)
        {
            string[] lines = code.Split('\n');
            var result = new List<SyntaxSpan>[lineCount];
            bool inComment = false;
            for (int i = 0; i < lineCount; i++)
            {
                string line = i < lines.Length ? lines[i] : string.Empty;
                if (starts is not null && i < starts.Length)
                    starts[i] = new CodeLineStart(0, inComment ? "comment" : null);

                if (line.StartsWith("/*", StringComparison.Ordinal))
                {
                    inComment = true;
                    result[i] = [new SyntaxSpan(0, line.Length, SyntaxKind.Comment)];
                }
                else if (line.StartsWith("*/", StringComparison.Ordinal))
                {
                    result[i] = [new SyntaxSpan(0, line.Length, SyntaxKind.Comment)];
                    inComment = false;
                }
                else if (inComment)
                {
                    result[i] = line.Length > 0 ? [new SyntaxSpan(0, line.Length, SyntaxKind.Comment)] : [];
                }
                else if (line == "let shared = 42;")
                {
                    result[i] =
                    [
                        new SyntaxSpan(0, 3, SyntaxKind.Keyword),
                        new SyntaxSpan(4, 6, SyntaxKind.Name),
                        new SyntaxSpan(11, 1, SyntaxKind.Operator),
                        new SyntaxSpan(13, 2, SyntaxKind.Number),
                        new SyntaxSpan(15, 1, SyntaxKind.Punctuation),
                    ];
                }
                else
                {
                    result[i] = line.Length > 0 ? [new SyntaxSpan(0, line.Length, SyntaxKind.Name)] : [];
                }
            }
            return result;
        }
    }

    [Fact]
    public void Multi_token_expressions_split_minimap_colours_and_identical_lines_do_not_collide_across_contexts()
    {
        // 1. Single contiguous non-whitespace expression: target.SetValue("key",123);
        var exprCode = new CodeEditor("target.SetValue(\"key\",123);")
        {
            Size = new Vector2(820.0f, 320.0f),
            Minimap = true,
        };
        exprCode.UpdateTree(1.0f / 60.0f);
        exprCode.SemanticSpans =
        [
            new SemanticSpan(0, 0, 6, SyntaxKind.Class),
            new SemanticSpan(0, 7, 8, SyntaxKind.Method),
        ];

        UIDrawList exprList = Paint(exprCode, Screen, tick: 1);
        UISyntaxColors exprColors = CodeLanguages.ColorsFor(exprCode.Highlighter, Skin.Palette);
        List<SpriteItem> exprQuads = MinimapBarQuadsOnRow(exprList, exprCode, 0);
        HashSet<uint> exprRgbs = [.. exprQuads.Select(q => q.Color & 0x00FFFFFFu)];

        Assert.True(exprQuads.Count >= 4, $"Expected at least 4 distinct token bars, got {exprQuads.Count}.");
        Assert.Contains(RgbOf(exprColors.Of(SyntaxKind.Class)), exprRgbs);
        Assert.Contains(RgbOf(exprColors.Of(SyntaxKind.Method)), exprRgbs);
        Assert.Contains(RgbOf(exprColors.Of(SyntaxKind.Text)), exprRgbs);
        Assert.Contains(RgbOf(exprColors.Of(SyntaxKind.Number)), exprRgbs);

        // 2. Identical line text inside vs outside a multi-line comment must never collide in minimap slots.
        string blockText = string.Join('\n',
        [
            "/*",
            "let shared = 42;",
            "*/",
            "let shared = 42;",
        ]);
        var contextCode = new CodeEditor(blockText)
        {
            Size = new Vector2(820.0f, 320.0f),
            Minimap = true,
            Highlighter = new BlockCommentTestHighlighter(),
        };
        contextCode.UpdateTree(1.0f / 60.0f);

        UIDrawList contextList = Paint(contextCode, Screen, tick: 2);
        UISyntaxColors contextColors = CodeLanguages.ColorsFor(contextCode.Highlighter, Skin.Palette);
        uint commentRgb = RgbOf(contextColors.Of(SyntaxKind.Comment));
        uint keywordRgb = RgbOf(contextColors.Of(SyntaxKind.Keyword));
        uint numberRgb = RgbOf(contextColors.Of(SyntaxKind.Number));

        HashSet<uint> commentedLineRgbs = [.. MinimapBarQuadsOnRow(contextList, contextCode, 1).Select(q => q.Color & 0x00FFFFFFu)];
        HashSet<uint> activeLineRgbs = [.. MinimapBarQuadsOnRow(contextList, contextCode, 3).Select(q => q.Color & 0x00FFFFFFu)];

        Assert.Contains(commentRgb, commentedLineRgbs);
        Assert.DoesNotContain(keywordRgb, commentedLineRgbs);
        Assert.DoesNotContain(numberRgb, commentedLineRgbs);

        Assert.Contains(keywordRgb, activeLineRgbs);
        Assert.Contains(numberRgb, activeLineRgbs);
        Assert.DoesNotContain(commentRgb, activeLineRgbs);
    }

    [Fact]
    public void Right_anchored_CodeEditor_minimap_and_ScrollPanel_scrollbar_stay_pinned_when_MinX_shifts_under_LayoutMoves()
    {
        // CodeEditor minimap stays pinned at Bounds.Max.X = 900 when Bounds.Min.X shifts from 0 to 40.
        string text = string.Join('\n', Enumerable.Range(0, 80).Select(i => $"let line_{i} = {i};"));
        var code = new CodeEditor(text)
        {
            Minimap = true,
        };
        code.UpdateTree(1.0f / 60.0f);

        var rectA = new UIRect(new Vector2(0.0f, 0.0f), new Vector2(900.0f, 500.0f));
        var rectB = new UIRect(new Vector2(40.0f, 0.0f), new Vector2(900.0f, 500.0f));

        UIDrawList tickA = Paint(code, rectA, tick: 1, layoutMoves: true);
        Assert.Null(tickA.FramesDiffer());
        float expectedMinimapLeft = code.CodeBounds.Max.X;

        UIDrawList tickB = Paint(code, rectB, tick: 2, layoutMoves: true);
        Assert.Null(tickB.FramesDiffer());
        Assert.Equal(expectedMinimapLeft, code.CodeBounds.Max.X, 0.01f);

        var between = new UIInBetween();
        between.Frames(tickA.FrameList, tickB.FrameList, 0.5f);
        SpriteItem[] halfway = between.FramedQuads.ToArray();

        // Compare minimap bar X coordinates in tickB vs halfway: must stay pinned (zero lateral shift).
        float tickBMinX = float.PositiveInfinity;
        foreach (SpriteItem item in tickB.Items)
        {
            if (item.Origin.X >= expectedMinimapLeft && item.Origin.X < expectedMinimapLeft + 90.0f && item.AxisY.Y is > 0.0f and <= 4.0f)
                tickBMinX = MathF.Min(tickBMinX, item.Origin.X);
        }

        float halfwayMinX = float.PositiveInfinity;
        foreach (SpriteItem item in halfway)
        {
            if (item.Origin.X >= expectedMinimapLeft - 30.0f && item.Origin.X < expectedMinimapLeft + 90.0f && item.AxisY.Y is > 0.0f and <= 4.0f)
                halfwayMinX = MathF.Min(halfwayMinX, item.Origin.X);
        }

        Assert.True(float.IsFinite(tickBMinX) && float.IsFinite(halfwayMinX), "Expected minimap bar quads to be drawn.");
        Assert.Equal(tickBMinX, halfwayMinX, 0.01f);

        // ScrollPanel vertical scrollbar stays pinned at Bounds.Max.X = 400 when Bounds.Min.X shifts from 0 to 40.
        var panel = new ScrollPanel { Fade = 0.0f };
        var stack = panel.Add(new StackPanel { Direction = UIDirection.Vertical, Spacing = 0.0f });
        for (int i = 0; i < 20; i++)
            stack.Add(new Panel { Size = new Vector2(100.0f, 30.0f) });

        var scrollRectA = new UIRect(new Vector2(0.0f, 0.0f), new Vector2(400.0f, 200.0f));
        var scrollRectB = new UIRect(new Vector2(40.0f, 0.0f), new Vector2(400.0f, 200.0f));

        UIDrawList scrollA = Paint(panel, scrollRectA, tick: 1, layoutMoves: true);
        Assert.Null(scrollA.FramesDiffer());
        UIDrawList scrollB = Paint(panel, scrollRectB, tick: 2, layoutMoves: true);
        Assert.Null(scrollB.FramesDiffer());

        var scrollBetween = new UIInBetween();
        scrollBetween.Frames(scrollA.FrameList, scrollB.FrameList, 0.5f);
        SpriteItem[] scrollHalfway = scrollBetween.FramedQuads.ToArray();

        float barMaxB = scrollB.Items.ToArray().Where(q => q.Origin.X >= 360.0f).Max(q => q.Origin.X + q.AxisX.X);
        float barMaxHalf = scrollHalfway.Where(q => q.Origin.X >= 340.0f).Max(q => q.Origin.X + q.AxisX.X);
        Assert.Equal(barMaxB, barMaxHalf, 0.01f);
    }

    [Fact]
    public void Top_anchored_CodeEditor_and_ScrollPanel_stay_pinned_vertically_when_MinY_shifts_under_LayoutMoves()
    {
        // When a bottom panel unfolds underneath CodeEditor, Bounds.Min.Y rises while Bounds.Max.Y stays fixed.
        // CodeEditor's top-anchored text, gutter, minimap, and scrollbar must stay pinned vertically (zero sawtooth jiggle).
        string text = string.Join('\n', Enumerable.Range(0, 80).Select(i => $"let line_{i} = {i};"));
        var code = new CodeEditor(text)
        {
            Minimap = true,
        };
        code.UpdateTree(1.0f / 60.0f);

        var rectA = new UIRect(new Vector2(0.0f, 40.0f), new Vector2(900.0f, 500.0f));
        var rectB = new UIRect(new Vector2(0.0f, 80.0f), new Vector2(900.0f, 500.0f));

        UIDrawList tickA = Paint(code, rectA, tick: 1, layoutMoves: true);
        Assert.Null(tickA.FramesDiffer());
        UIDrawList tickB = Paint(code, rectB, tick: 2, layoutMoves: true);
        Assert.Null(tickB.FramesDiffer());

        var between = new UIInBetween();
        between.Frames(tickA.FrameList, tickB.FrameList, 0.5f);
        SpriteItem[] halfway = between.FramedQuads.ToArray();

        // Check top-most text/gutter quad Y inside the editor body: must not dip downward between ticks.
        float codeMaxX = code.CodeBounds.Max.X;
        float tickBTopY = tickB.Items.ToArray()
            .Where(q => q.Origin.X < codeMaxX && q.AxisY.Y is > 0.0f and < 40.0f)
            .Max(q => q.Origin.Y + q.AxisY.Y);
        float halfwayTopY = halfway
            .Where(q => q.Origin.X < codeMaxX && q.AxisY.Y is > 0.0f and < 40.0f)
            .Max(q => q.Origin.Y + q.AxisY.Y);
        Assert.Equal(tickBTopY, halfwayTopY, 0.01f);

        // Check minimap bar quads stay pinned vertically too.
        float minimapTopB = tickB.Items.ToArray()
            .Where(q => q.Origin.X >= codeMaxX && q.Origin.X < codeMaxX + 90.0f && q.AxisY.Y is > 0.0f and <= 4.0f)
            .Max(q => q.Origin.Y + q.AxisY.Y);
        float minimapTopHalf = halfway
            .Where(q => q.Origin.X >= codeMaxX && q.Origin.X < codeMaxX + 90.0f && q.AxisY.Y is > 0.0f and <= 4.0f)
            .Max(q => q.Origin.Y + q.AxisY.Y);
        Assert.Equal(minimapTopB, minimapTopHalf, 0.01f);

        // ScrollPanel children and vertical scrollbar also stay pinned vertically when Min.Y rises.
        var panel = new ScrollPanel { Fade = 0.0f };
        var stack = panel.Add(new StackPanel { Direction = UIDirection.Vertical, Spacing = 0.0f });
        for (int i = 0; i < 20; i++)
            stack.Add(new Panel { Size = new Vector2(100.0f, 30.0f) });

        var scrollRectA = new UIRect(new Vector2(0.0f, 40.0f), new Vector2(400.0f, 300.0f));
        var scrollRectB = new UIRect(new Vector2(0.0f, 80.0f), new Vector2(400.0f, 300.0f));

        UIDrawList scrollA = Paint(panel, scrollRectA, tick: 1, layoutMoves: true);
        Assert.Null(scrollA.FramesDiffer());
        UIDrawList scrollB = Paint(panel, scrollRectB, tick: 2, layoutMoves: true);
        Assert.Null(scrollB.FramesDiffer());

        var scrollBetween = new UIInBetween();
        scrollBetween.Frames(scrollA.FrameList, scrollB.FrameList, 0.5f);
        SpriteItem[] scrollHalfway = scrollBetween.FramedQuads.ToArray();

        float barTopB = scrollB.Items.ToArray().Where(q => q.Origin.X >= 360.0f).Max(q => q.Origin.Y + q.AxisY.Y);
        float barTopHalf = scrollHalfway.Where(q => q.Origin.X >= 360.0f).Max(q => q.Origin.Y + q.AxisY.Y);
        Assert.Equal(barTopB, barTopHalf, 0.01f);
    }

    [Fact]
    public void Flat_selected_button_draws_chosen_pill_without_stacking_hover_fill_unless_pointer_hovered()
    {
        var button = new Button("Tab")
        {
            Style = "button_flat",
            Selected = true,
            Size = new Vector2(120.0f, 32.0f),
        };
        var bounds = new UIRect(Vector2.Zero, new Vector2(120.0f, 32.0f));

        uint chosenPacked = SpriteItem.PackColor(Skin.AccentColor with { W = 0.18f });
        uint chosenHoveredPacked = SpriteItem.PackColor(Skin.AccentColor with { W = 0.26f });
        uint outlinePacked = SpriteItem.PackColor(Skin.AccentColor with { W = 0.45f });
        Assert.NotEqual(chosenPacked, chosenHoveredPacked);

        // Selected but not pointer-hovered: draws resting chosen pill fill + hairline outline.
        button.IsHovered = false;
        UIDrawList selectedOnly = Paint(button, bounds, tick: 1);
        SpriteItem[] selectedItems = selectedOnly.Items.ToArray();
        Assert.Contains(selectedItems, item => (item.Flags & SpriteItem.NoTexture) != 0 && item.Color == chosenPacked);
        Assert.Contains(selectedItems, item => (item.Flags & SpriteItem.NoTexture) != 0 && item.Color == outlinePacked);
        Assert.DoesNotContain(selectedItems, item => (item.Flags & SpriteItem.NoTexture) != 0 && item.Color == chosenHoveredPacked);

        // Selected and pointer-hovered: switches to hovered chosen fill + hairline outline.
        button.IsHovered = true;
        UIDrawList selectedHovered = Paint(button, bounds, tick: 2);
        SpriteItem[] hoveredItems = selectedHovered.Items.ToArray();
        Assert.Contains(hoveredItems, item => (item.Flags & SpriteItem.NoTexture) != 0 && item.Color == chosenHoveredPacked);
        Assert.Contains(hoveredItems, item => (item.Flags & SpriteItem.NoTexture) != 0 && item.Color == outlinePacked);
    }

    [Fact]
    public void GlassPointerChanged_invalidates_only_when_pointer_moves_near_beveled_glass_panes()
    {
        var camera = new Camera2D(new Vector2(800.0f, 600.0f));
        Vector2 size = new(800.0f, 600.0f);
        Vector2 none = new(float.NegativeInfinity), all = new(float.PositiveInfinity);
        var seen = camera.Bounds;
        Vector2 centerWorld = new(seen.X + seen.Width * 0.5f, seen.Y + seen.Height * 0.5f);

        // Pane centered in the viewport so its visible pixel rect is well-defined and inside [0..800, 0..600].
        var beveled = new UIGlassPane(0, centerWorld - new Vector2(100.0f, 60.0f), centerWorld + new Vector2(100.0f, 60.0f), none, all, 12.0f, 16.0f, 1.0f, Bend: 16.0f, Lens: 1.0f);
        var flatFrosted = new UIGlassPane(0, centerWorld - new Vector2(100.0f, 60.0f), centerWorld + new Vector2(100.0f, 60.0f), none, all, 12.0f, 16.0f, 1.0f, Bend: 0.0f, Lens: 0.0f);

        var (beveledPx, _) = UIGlassPass.Pixels(beveled, camera, size);
        Vector2 insideA = new((beveledPx.X + beveledPx.Z) * 0.5f, (beveledPx.Y + beveledPx.W) * 0.5f);
        Vector2 insideB = insideA + new Vector2(12.0f, 0.0f);
        Vector2 subPixel = insideB + new Vector2(0.2f, 0.1f);
        Vector2 farA = new(beveledPx.Z + 600.0f, beveledPx.W + 600.0f);
        Vector2 farB = farA + new Vector2(15.0f, 0.0f);

        UIGlassPane[] beveledPanes = [beveled];
        UIGlassPane[] flatPanes = [flatFrosted];

        // Moving across the beveled pane invalidates retained replay so uPointer updates smoothly.
        Assert.True(UICompositor.GlassPointerChanged(beveledPanes, camera, size, insideA, insideB));

        // Stationary pointer (< 0.5 px) keeps retained replay active.
        Assert.False(UICompositor.GlassPointerChanged(beveledPanes, camera, size, insideB, subPixel));

        // Leaving the pane's reach invalidates once so the rim glint clears cleanly.
        Assert.True(UICompositor.GlassPointerChanged(beveledPanes, camera, size, insideB, farA));

        // Moving while far outside reach keeps retained replay active.
        Assert.False(UICompositor.GlassPointerChanged(beveledPanes, camera, size, farA, farB));

        // Flat frosted glass (Bend == 0) never reads uPointer in glass.slang -> always keeps retained replay.
        Assert.False(UICompositor.GlassPointerChanged(flatPanes, camera, size, insideA, insideB));
    }

    [Fact]
    public void Button_Tone_and_Tinted_script_invalidate_PaintVersion_and_paint_icon_only_IconColor()
    {
        UISymbols.EnsureLoaded();

        var button = new Button
        {
            Style = "button_flat",
            Icon = "pulse-dot",
            Size = new Vector2(36.0f, 32.0f),
        };
        var bounds = new UIRect(Vector2.Zero, new Vector2(36.0f, 32.0f));

        // Script properties read/write "tone" and "tinted" (both fast-path ApplyScript and Object.Properties) and invalidate PaintVersion.
        long baseVersion = VersionOf(button);
        button.ApplyScript(new Horizon.HIDL.Runtime.ObjectValue(new Dictionary<string, Horizon.HIDL.Runtime.IRuntimeValue>
        {
            ["tone"] = new Horizon.HIDL.Runtime.StringValue("info"),
            ["tinted"] = Horizon.HIDL.Runtime.Values.True
        }));
        Assert.Equal(UITone.Info, button.Tone);
        Assert.True(button.Tinted);
        long infoVersion = VersionOf(button);
        Assert.NotEqual(baseVersion, infoVersion);

        var toneProp = Assert.IsType<Horizon.HIDL.Runtime.NativeValue>(button.Object.Properties["tone"]);
        toneProp.MutatorCallback(new Horizon.HIDL.Runtime.StringValue("success"));
        Assert.Equal(UITone.Success, button.Tone);
        long tonedVersion = VersionOf(button);
        Assert.NotEqual(infoVersion, tonedVersion);

        var tintedProp = Assert.IsType<Horizon.HIDL.Runtime.NativeValue>(button.Object.Properties["tinted"]);
        tintedProp.MutatorCallback(Horizon.HIDL.Runtime.Values.False);
        Assert.False(button.Tinted);
        Assert.NotEqual(tonedVersion, VersionOf(button));
        tintedProp.MutatorCallback(Horizon.HIDL.Runtime.Values.True);

        // Tinted flat button draws soft semantic fill + hairline outline + icon in SuccessColor when enabled.
        UIDrawList enabledList = Paint(button, bounds, tick: 1);
        SpriteItem[] enabledItems = enabledList.Items.ToArray();
        Assert.Contains(enabledItems, item => (item.Flags & SpriteItem.NoTexture) != 0 && item.Color == SpriteItem.PackColor(Skin.SuccessColor with { W = 0.13f }));
        Assert.Contains(enabledItems, item => (item.Flags & SpriteItem.NoTexture) != 0 && item.Color == SpriteItem.PackColor(Skin.SuccessColor with { W = 0.32f }));
        Assert.Contains(enabledItems, item => item.Color == SpriteItem.PackColor(Skin.SuccessColor));

        // Explicit IconColor wins over Tone even on icon-only buttons (Label == "").
        Vector4 explicitTint = new(0.95f, 0.35f, 0.75f, 1.0f);
        button.IconColor = explicitTint;
        UIDrawList iconOverrideList = Paint(button, bounds, tick: 2);
        Assert.Contains(iconOverrideList.Items.ToArray(), item => item.Color == SpriteItem.PackColor(explicitTint));

        // When Label is also present, icon uses semantic Tone while text stays ControlTextColor.
        button.IconColor = null;
        button.Label = "Run";
        UIDrawList iconAndLabelList = Paint(button, new UIRect(Vector2.Zero, new Vector2(100.0f, 32.0f)), tick: 3);
        Assert.Contains(iconAndLabelList.Items.ToArray(), item => item.Color == SpriteItem.PackColor(Skin.SuccessColor));
        Assert.Contains(iconAndLabelList.Items.ToArray(), item => item.Color == SpriteItem.PackColor(Skin.ControlTextColor));

        // Disabled flat tinted button drops tinted pill fills and switches icon to muted disabled ink.
        button.Label = string.Empty;
        button.IconColor = explicitTint;
        button.Enabled = false;
        UIDrawList disabledList = Paint(button, bounds, tick: 4);
        SpriteItem[] disabledItems = disabledList.Items.ToArray();
        Assert.DoesNotContain(disabledItems, item => (item.Flags & SpriteItem.NoTexture) != 0 && item.Color == SpriteItem.PackColor(Skin.SuccessColor with { W = 0.13f }));
        Assert.DoesNotContain(disabledItems, item => item.Color == SpriteItem.PackColor(explicitTint));
    }

    private static long VersionOf(Button button) =>
        (long)typeof(UIComponent).GetProperty("PaintVersion", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!.GetValue(button)!;
}
