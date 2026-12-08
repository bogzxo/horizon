using System.Numerics;

using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

public partial class DockWorkspace
{
    private sealed class ArrangedGroup
    {
        public required DockTabGroupNode Node { get; init; }
        public required UIRect Rect { get; init; }
        public required UIRect HeaderRect { get; init; }
        public required UIRect SubtitleRect { get; init; }
        public required UIRect BodyRect { get; init; }
        public float TitleMinX { get; set; }
        public float TitleMaxX { get; set; }
        public DockPane? ActivePane { get; init; }
        public List<DockPaneHost.TabSlot> Tabs { get; } = [];
        public List<DockPaneHost.ButtonSlot> HeaderButtons { get; } = [];
    }

    private sealed class ArrangedSplitter
    {
        public required DockSplitNode Node { get; init; }
        public required UIRect VisualRect { get; init; }
        public required UIRect HitRect { get; init; }
        public required float AvailableExtent { get; init; }
        public required float FirstMin { get; init; }
        public required float SecondMin { get; init; }
    }

    private sealed class ArrangedFloating
    {
        public required DockFloatingState State { get; init; }
        public required DockPane Pane { get; init; }
        public required UIRect WindowRect { get; init; }
        public required UIRect TitleRect { get; init; }
        public required UIRect SubtitleRect { get; init; }
        public required UIRect BodyRect { get; init; }
        public required UIRect GripRect { get; init; }
        public float TitleMinX { get; set; }
        public float TitleMaxX { get; set; }
        public List<DockPaneHost.TabSlot> Tabs { get; } = [];
        public List<DockPaneHost.ButtonSlot> TitleButtons { get; } = [];
    }

    private readonly List<ArrangedGroup> arrangedDocked = [];
    private readonly List<ArrangedSplitter> arrangedSplitters = [];
    private readonly List<ArrangedFloating> arrangedFloating = [];
    private UIRect arrangedContentRect;
    private UIRect? arrangedCenterRect;

    private static readonly Vector2 CENTER_MIN_SIZE = new(120.0f, 80.0f);

    protected override Vector2 Measure(UISkin skin)
    {
        Vector2 min = layout.Root is not null ? ComputeNodeMinSize(layout.Root) : new Vector2(200.0f, 150.0f);
        return Vector2.Max(min, new Vector2(200.0f, 150.0f));
    }

    protected override void Arrange(UIRect content)
    {
        arrangedContentRect = content;
        arrangedDocked.Clear();
        arrangedSplitters.Clear();
        arrangedFloating.Clear();
        arrangedCenterRect = null;

        if (content.Width > 0.0f && content.Height > 0.0f)
        {
            if (layout.Root is not null)
                ArrangeNode(layout.Root, content);
            else if (centerContent is not null)
            {
                arrangedCenterRect = content;
                centerContent.ArrangeTree(content);
            }

            ClampAllFloatingToWorkspace();
            ArrangeFloatingPanes(content);
        }
    }

    private void ArrangeCurrentBounds()
    {
        if (Bounds.Width > 0.0f && Bounds.Height > 0.0f)
            Arrange(Bounds.Shrink(Padding));
    }

    private void ArrangeNode(DockLayoutNode node, UIRect area)
    {
        if (area.Width <= 0.0f || area.Height <= 0.0f)
            return;

        if (node is DockTabGroupNode group)
        {
            ArrangeLeafGroup(group, area);
            return;
        }

        if (node is not DockSplitNode split)
            return;

        float splitter = MathF.Max(1.0f, EffectiveSplitterSize);
        float splitterHit = EffectiveSplitterHit;
        Vector2 firstMin = ComputeNodeMinSize(split.First);
        Vector2 secondMin = ComputeNodeMinSize(split.Second);

        if (split.Orientation == DockSplitOrientation.Horizontal)
        {
            float usable = MathF.Max(0.0f, area.Width - splitter);
            float firstW = ResolveSplitExtent(usable, split.Ratio, firstMin.X, secondMin.X);
            float xSplit = area.Min.X + firstW;

            var firstRect = new UIRect(area.Min, new Vector2(xSplit, area.Max.Y));
            var secondRect = new UIRect(new Vector2(MathF.Min(area.Max.X, xSplit + splitter), area.Min.Y), area.Max);
            var visualRect = new UIRect(new Vector2(xSplit, area.Min.Y), new Vector2(MathF.Min(area.Max.X, xSplit + splitter), area.Max.Y));
            float hitPad = MathF.Max(0.0f, (splitterHit - splitter) * 0.5f);
            var hitRect = new UIRect(new Vector2(visualRect.Min.X - hitPad, area.Min.Y), new Vector2(visualRect.Max.X + hitPad, area.Max.Y));

            arrangedSplitters.Add(new ArrangedSplitter
            {
                Node = split,
                VisualRect = visualRect,
                HitRect = hitRect,
                AvailableExtent = MathF.Max(1.0f, usable),
                FirstMin = firstMin.X,
                SecondMin = secondMin.X
            });

            ArrangeNode(split.First, firstRect);
            ArrangeNode(split.Second, secondRect);
        }
        else
        {
            // Y points up: First sits on TOP ([splitterTop, area.Max.Y]), Second sits on BOTTOM ([area.Min.Y, splitterBottom]).
            float usable = MathF.Max(0.0f, area.Height - splitter);
            float firstH = ResolveSplitExtent(usable, split.Ratio, firstMin.Y, secondMin.Y);
            float yTopStart = area.Max.Y - firstH;
            float ySplitterBottom = MathF.Max(area.Min.Y, yTopStart - splitter);

            var firstRect = new UIRect(new Vector2(area.Min.X, yTopStart), area.Max);
            var secondRect = new UIRect(area.Min, new Vector2(area.Max.X, ySplitterBottom));
            var visualRect = new UIRect(new Vector2(area.Min.X, ySplitterBottom), new Vector2(area.Max.X, yTopStart));
            float hitPad = MathF.Max(0.0f, (splitterHit - splitter) * 0.5f);
            var hitRect = new UIRect(new Vector2(area.Min.X, visualRect.Min.Y - hitPad), new Vector2(area.Max.X, visualRect.Max.Y + hitPad));

            arrangedSplitters.Add(new ArrangedSplitter
            {
                Node = split,
                VisualRect = visualRect,
                HitRect = hitRect,
                AvailableExtent = MathF.Max(1.0f, usable),
                FirstMin = firstMin.Y,
                SecondMin = secondMin.Y
            });

            ArrangeNode(split.First, firstRect);
            ArrangeNode(split.Second, secondRect);
        }
    }

    private void ArrangeLeafGroup(DockTabGroupNode group, UIRect area)
    {
        if (group.IsCenterSlot && group.PaneIds.Count == 0)
        {
            arrangedCenterRect = area;
            centerContent?.ArrangeTree(area);
            return;
        }

        if (group.PaneIds.Count == 0)
            return;

        UISkin? skin = Module?.Compositor.Skin;
        DockPane? active = ResolveActivePane(group);
        float headerH = MathF.Min(EffectiveHeaderHeight, MathF.Max(20.0f, area.Height));
        var headerRect = new UIRect(new Vector2(area.Min.X, area.Max.Y - headerH), area.Max);
        float subH = MathF.Min(DockPaneHost.EffectiveSubtitleHeight(active), MathF.Max(0.0f, headerRect.Min.Y - area.Min.Y));
        var subtitleRect = subH > 0.0f
            ? new UIRect(new Vector2(area.Min.X, headerRect.Min.Y - subH), new Vector2(area.Max.X, headerRect.Min.Y))
            : default;
        float bodyTop = subH > 0.0f ? subtitleRect.Min.Y : headerRect.Min.Y;
        var bodyRect = new UIRect(area.Min, new Vector2(area.Max.X, MathF.Max(area.Min.Y, bodyTop)));

        var arranged = new ArrangedGroup
        {
            Node = group,
            Rect = area,
            HeaderRect = headerRect,
            SubtitleRect = subtitleRect,
            BodyRect = bodyRect,
            ActivePane = active
        };

        DockPaneHost.BuildHeaderChrome(
            headerRect,
            active,
            group.PaneIds,
            isFloating: false,
            skin,
            arranged.HeaderButtons,
            arranged.Tabs,
            out float titleMinX,
            out float titleMaxX,
            id => paneMap.TryGetValue(id, out DockPane? p) ? p : null,
            Resolve);
        arranged.TitleMinX = titleMinX;
        arranged.TitleMaxX = titleMaxX;

        arrangedDocked.Add(arranged);
        if (active is not null && bodyRect.Width > 0.0f && bodyRect.Height > 0.0f)
            active.Content.ArrangeTree(bodyRect);
    }

    private void ArrangeFloatingPanes(UIRect content)
    {
        UISkin? skin = Module?.Compositor.Skin;
        for (int i = 0; i < layout.Floating.Count; i++)
        {
            DockFloatingState fs = layout.Floating[i];
            if (!paneMap.TryGetValue(fs.PaneId, out DockPane? pane))
                continue;

            Vector2 minPos = content.Min + new Vector2(fs.X, fs.Y);
            var windowRect = new UIRect(minPos, minPos + new Vector2(fs.Width, fs.Height));
            float headerH = MathF.Min(EffectiveHeaderHeight, MathF.Max(20.0f, windowRect.Height));
            var titleRect = new UIRect(new Vector2(windowRect.Min.X, windowRect.Max.Y - headerH), windowRect.Max);
            float subH = MathF.Min(DockPaneHost.EffectiveSubtitleHeight(pane), MathF.Max(0.0f, titleRect.Min.Y - windowRect.Min.Y));
            var subtitleRect = subH > 0.0f
                ? new UIRect(new Vector2(windowRect.Min.X, titleRect.Min.Y - subH), new Vector2(windowRect.Max.X, titleRect.Min.Y))
                : default;
            float bodyTop = subH > 0.0f ? subtitleRect.Min.Y : titleRect.Min.Y;
            var bodyRect = new UIRect(windowRect.Min, new Vector2(windowRect.Max.X, MathF.Max(windowRect.Min.Y, bodyTop)));
            var gripRect = new UIRect(new Vector2(windowRect.Max.X - FLOAT_GRIP, windowRect.Min.Y), new Vector2(windowRect.Max.X, windowRect.Min.Y + FLOAT_GRIP));

            var arranged = new ArrangedFloating
            {
                State = fs,
                Pane = pane,
                WindowRect = windowRect,
                TitleRect = titleRect,
                SubtitleRect = subtitleRect,
                BodyRect = bodyRect,
                GripRect = gripRect
            };

            DockPaneHost.BuildHeaderChrome(
                titleRect,
                pane,
                [pane.Id],
                isFloating: true,
                skin,
                arranged.TitleButtons,
                arranged.Tabs,
                out float titleMinX,
                out float titleMaxX);
            arranged.TitleMinX = titleMinX;
            arranged.TitleMaxX = titleMaxX;
            arrangedFloating.Add(arranged);

            if (bodyRect.Width > 0.0f && bodyRect.Height > 0.0f)
                pane.Content.ArrangeTree(bodyRect);
        }
    }

    private Vector2 ComputeNodeMinSize(DockLayoutNode node)
    {
        switch (node)
        {
            case DockTabGroupNode group:
                if (group.IsCenterSlot && group.PaneIds.Count == 0)
                    return centerContent is not null ? Vector2.Max(CENTER_MIN_SIZE, centerContent.MinSize) : CENTER_MIN_SIZE;

                Vector2 maxPaneMin = new(120.0f, 60.0f);
                for (int i = 0; i < group.PaneIds.Count; i++)
                {
                    if (paneMap.TryGetValue(group.PaneIds[i], out DockPane? pane))
                        maxPaneMin = Vector2.Max(maxPaneMin, pane.MinSize);
                }

                return new Vector2(maxPaneMin.X, maxPaneMin.Y + EffectiveHeaderHeight);

            case DockSplitNode split:
                Vector2 first = ComputeNodeMinSize(split.First);
                Vector2 second = ComputeNodeMinSize(split.Second);
                float splitThick = EffectiveSplitterSize;
                return split.Orientation == DockSplitOrientation.Horizontal
                    ? new Vector2(first.X + splitThick + second.X, MathF.Max(first.Y, second.Y))
                    : new Vector2(MathF.Max(first.X, second.X), first.Y + splitThick + second.Y);

            default:
                return CENTER_MIN_SIZE;
        }
    }

    private static float ResolveSplitExtent(float usable, float ratio, float firstMin, float secondMin)
    {
        if (usable <= 0.0f)
            return 0.0f;

        if (firstMin + secondMin > usable)
        {
            float sum = MathF.Max(1.0f, firstMin + secondMin);
            return usable * (firstMin / sum);
        }

        float desired = Math.Clamp(ratio, 0.05f, 0.95f) * usable;
        return Math.Clamp(desired, firstMin, usable - secondMin);
    }

    private DockPane? ResolveActivePane(DockTabGroupNode group)
    {
        if (group.ActivePaneId is not null && group.PaneIds.Contains(group.ActivePaneId) && paneMap.TryGetValue(group.ActivePaneId, out DockPane? current))
            return current;

        for (int i = 0; i < group.PaneIds.Count; i++)
        {
            if (paneMap.TryGetValue(group.PaneIds[i], out DockPane? firstValid))
            {
                group.ActivePaneId = firstValid.Id;
                return firstValid;
            }
        }

        return null;
    }

    private void PlaceRegisteredPaneIfMissing(DockPane pane)
    {
        if (!layout.Visibility.TryGetValue(pane.Id, out bool visible))
        {
            visible = pane.DefaultVisible;
            layout.Visibility[pane.Id] = visible;
        }

        if (!visible)
        {
            RemovePaneFromTreeAndFloating(pane.Id);
            if (!layout.RememberedPlacements.ContainsKey(pane.Id))
            {
                layout.RememberedPlacements[pane.Id] = new DockSavedPlacement
                {
                    Side = pane.DefaultSide,
                    AnchorTargetIsCenter = centerContent is not null,
                    Ratio = ClampRatio(pane.DefaultRatio),
                    FloatingBounds = pane.DefaultSide == DockSide.Float
                        ? CreateFloatingState(pane, null, null)
                        : null
                };
            }
            return;
        }

        if (IsPaneInLayout(pane.Id))
            return;

        RestorePaneFromPlacement(pane);
    }

    private void RestorePaneFromPlacement(DockPane pane)
    {
        if (layout.RememberedPlacements.TryGetValue(pane.Id, out DockSavedPlacement? saved))
        {
            RestorePaneFromSavedPlacement(pane, saved, allowExternal: true);
            return;
        }

        if (pane.DefaultSide == DockSide.Float && pane.CanFloat)
        {
            DockFloatingState floating = CreateFloatingState(pane, null, null);
            layout.Floating.Add(floating);
            ClampFloatingState(floating, pane);
            return;
        }

        DockSide defaultSide = pane.DefaultSide == DockSide.Float ? DockSide.Left : pane.DefaultSide;
        if (defaultSide == DockSide.Center && FindFirstDockGroup(layout.Root) is { } tabGroup)
        {
            AddPaneToTabGroup(tabGroup, pane.Id, makeActive: true);
            return;
        }

        if (FindCenterSlot(layout.Root) is { } center && defaultSide != DockSide.Center)
        {
            SplitGroupWithPane(center, pane.Id, defaultSide, pane.DefaultRatio);
            return;
        }

        DockPaneAtRoot(pane.Id, defaultSide == DockSide.Center ? DockSide.Left : defaultSide, pane.DefaultRatio);
    }

    private void RestorePaneFromSavedPlacement(DockPane pane, DockSavedPlacement saved, bool allowExternal)
    {
        if (allowExternal && saved.ExternalZoneId is { Length: > 0 } extZoneId && pane.CanDock)
        {
            if (TryAcceptExternalZone(pane, extZoneId))
            {
                layout.ExternalZones[pane.Id] = extZoneId;
                return;
            }

            ReattachContentToWorkspace(pane);
        }

        if (saved.Side == DockSide.Float && pane.CanFloat)
        {
            DockFloatingState floating = CreateFloatingState(pane, null, saved.FloatingBounds);
            layout.Floating.Add(floating);
            ClampFloatingState(floating, pane);
            return;
        }

        if (saved.TabGroupPaneIds is { Count: > 0 })
        {
            for (int i = 0; i < saved.TabGroupPaneIds.Count; i++)
            {
                string siblingId = saved.TabGroupPaneIds[i];
                if (siblingId != pane.Id && FindTabGroupContaining(layout.Root, siblingId) is { } siblingGroup && !siblingGroup.IsCenterSlot)
                {
                    int insertAt = saved.TabIndex >= 0 ? Math.Clamp(saved.TabIndex, 0, siblingGroup.PaneIds.Count) : siblingGroup.PaneIds.Count;
                    siblingGroup.PaneIds.Insert(insertAt, pane.Id);
                    siblingGroup.ActivePaneId = pane.Id;
                    return;
                }
            }
        }

        if (saved.AnchorSubtreePaneIds is { Count: > 0 } || saved.AnchorTargetIsCenter)
        {
            DockLayoutNode? lca = FindLowestCommonAncestor(layout.Root, saved.AnchorSubtreePaneIds, saved.AnchorTargetIsCenter);
            if (lca is not null)
            {
                DockSide side = saved.Side is DockSide.Center or DockSide.Float ? pane.DefaultSide : saved.Side;
                if (side == DockSide.Center && lca is DockTabGroupNode lcaGroup && !lcaGroup.IsCenterSlot)
                    AddPaneToTabGroup(lcaGroup, pane.Id, makeActive: true);
                else if (side != DockSide.Center && side != DockSide.Float)
                    SplitNodeWithPane(lca, pane.Id, side, saved.Ratio);
                else
                    DockPaneAtRoot(pane.Id, DockSide.Left, saved.Ratio);
                return;
            }
        }

        if (saved.AnchorPaneId is not null && FindTabGroupContaining(layout.Root, saved.AnchorPaneId) is { } anchorGroup)
        {
            DockSide side = saved.Side is DockSide.Center or DockSide.Float ? pane.DefaultSide : saved.Side;
            if (side == DockSide.Center)
            {
                if (!anchorGroup.IsCenterSlot)
                    AddPaneToTabGroup(anchorGroup, pane.Id, makeActive: true);
                else
                    DockPaneAtRoot(pane.Id, DockSide.Left, saved.Ratio);
            }
            else
            {
                SplitGroupWithPane(anchorGroup, pane.Id, side, saved.Ratio);
            }
            return;
        }

        if (saved.AnchorTargetIsCenter && FindCenterSlot(layout.Root) is { } centerGroup)
        {
            DockSide side = saved.Side is DockSide.Center or DockSide.Float ? DockSide.Left : saved.Side;
            SplitGroupWithPane(centerGroup, pane.Id, side, saved.Ratio);
            return;
        }

        DockSide rootSide = saved.Side is DockSide.Center or DockSide.Float ? DockSide.Left : saved.Side;
        DockPaneAtRoot(pane.Id, rootSide, saved.Ratio);
    }

    private void CaptureRememberedPlacement(string paneId)
    {
        if (layout.ExternalZones.TryGetValue(paneId, out string? externalZoneId) && !string.IsNullOrWhiteSpace(externalZoneId))
        {
            layout.RememberedPlacements[paneId] = new DockSavedPlacement
            {
                Side = DockSide.Center,
                ExternalZoneId = externalZoneId
            };
            return;
        }

        for (int i = 0; i < layout.Floating.Count; i++)
        {
            if (layout.Floating[i].PaneId == paneId)
            {
                layout.RememberedPlacements[paneId] = new DockSavedPlacement
                {
                    Side = DockSide.Float,
                    FloatingBounds = layout.Floating[i].DeepClone()
                };
                return;
            }
        }

        if (FindLeafAndParent(layout.Root, null, false, paneId) is not var (group, parent, isFirst))
            return;

        DockSavedPlacement placement = new()
        {
            Side = DockSide.Left,
            Ratio = 0.22f
        };

        if (parent is not null)
        {
            placement.Side = parent.Orientation == DockSplitOrientation.Horizontal
                ? (isFirst ? DockSide.Left : DockSide.Right)
                : (isFirst ? DockSide.Top : DockSide.Bottom);
            placement.Ratio = ClampRatio(isFirst ? parent.Ratio : 1.0f - parent.Ratio);

            DockLayoutNode sibling = isFirst ? parent.Second : parent.First;
            placement.AnchorTargetIsCenter = FindCenterSlot(sibling) is not null;
            placement.AnchorPaneId = FindFirstPaneId(sibling);
            var subtreeIds = new List<string>();
            CollectPaneIds(sibling, subtreeIds);
            if (subtreeIds.Count > 0)
                placement.AnchorSubtreePaneIds = subtreeIds;
        }
        else if (group.PaneIds.Count <= 1)
        {
            placement.AnchorTargetIsCenter = centerContent is not null;
        }

        if (group.PaneIds.Count > 1)
        {
            placement.TabGroupPaneIds = [.. group.PaneIds];
            placement.TabIndex = group.PaneIds.IndexOf(paneId);
            for (int i = 0; i < group.PaneIds.Count; i++)
            {
                if (group.PaneIds[i] != paneId)
                {
                    placement.AnchorPaneId = group.PaneIds[i];
                    break;
                }
            }
            placement.Side = DockSide.Center;
        }

        layout.RememberedPlacements[paneId] = placement;
    }

    private void DockPaneAtRoot(string paneId, DockSide side, float ratio)
    {
        var newLeaf = new DockTabGroupNode
        {
            PaneIds = [paneId],
            ActivePaneId = paneId,
            IsCenterSlot = false
        };

        if (layout.Root is null)
        {
            layout.Root = newLeaf;
            return;
        }

        if (side == DockSide.Center)
        {
            if (FindFirstDockGroup(layout.Root) is { } existingGroup)
                AddPaneToTabGroup(existingGroup, paneId, makeActive: true);
            else
                SplitRoot(DockSplitOrientation.Horizontal, firstIsNew: true, newLeaf, ratio);
            return;
        }

        SplitRoot(
            side is DockSide.Left or DockSide.Right ? DockSplitOrientation.Horizontal : DockSplitOrientation.Vertical,
            firstIsNew: side is DockSide.Left or DockSide.Top,
            newLeaf,
            ratio);
    }

    private void SplitRoot(DockSplitOrientation orientation, bool firstIsNew, DockLayoutNode newLeaf, float ratio)
    {
        float clamped = ClampRatio(ratio);
        layout.Root = new DockSplitNode
        {
            Orientation = orientation,
            Ratio = firstIsNew ? clamped : 1.0f - clamped,
            First = firstIsNew ? newLeaf : layout.Root!,
            Second = firstIsNew ? layout.Root! : newLeaf
        };
    }

    private void SplitGroupWithPane(DockTabGroupNode targetGroup, string paneId, DockSide side, float ratio) =>
        SplitNodeWithPane(targetGroup, paneId, side, ratio);

    private void SplitNodeWithPane(DockLayoutNode targetNode, string paneId, DockSide side, float ratio)
    {
        var newLeaf = new DockTabGroupNode
        {
            PaneIds = [paneId],
            ActivePaneId = paneId,
            IsCenterSlot = false
        };

        DockSplitOrientation orientation = side is DockSide.Left or DockSide.Right
            ? DockSplitOrientation.Horizontal
            : DockSplitOrientation.Vertical;
        bool firstIsNew = side is DockSide.Left or DockSide.Top;
        float clamped = ClampRatio(ratio);

        var split = new DockSplitNode
        {
            Orientation = orientation,
            Ratio = firstIsNew ? clamped : 1.0f - clamped,
            First = firstIsNew ? newLeaf : targetNode,
            Second = firstIsNew ? targetNode : newLeaf
        };

        if (ReferenceEquals(layout.Root, targetNode))
        {
            layout.Root = split;
            return;
        }

        layout.Root = ReplaceNode(layout.Root, targetNode, split);
    }

    private static void AddPaneToTabGroup(DockTabGroupNode group, string paneId, bool makeActive)
    {
        if (!group.PaneIds.Contains(paneId))
            group.PaneIds.Add(paneId);

        if (makeActive || string.IsNullOrEmpty(group.ActivePaneId))
            group.ActivePaneId = paneId;
    }

    private void EnsureCenterSlotExists()
    {
        if (FindCenterSlot(layout.Root) is not null)
            return;

        var center = new DockTabGroupNode { IsCenterSlot = true };
        if (layout.Root is null)
        {
            layout.Root = center;
            return;
        }

        // Preserve any already-registered single pane's DefaultSide relative to CenterContent.
        if (layout.Root is DockTabGroupNode single && single.PaneIds.Count > 0 && paneMap.TryGetValue(single.PaneIds[0], out DockPane? p))
        {
            DockSide side = p.DefaultSide is DockSide.Center or DockSide.Float ? DockSide.Left : p.DefaultSide;
            DockSplitOrientation orient = side is DockSide.Left or DockSide.Right ? DockSplitOrientation.Horizontal : DockSplitOrientation.Vertical;
            bool firstIsPane = side is DockSide.Left or DockSide.Top;
            float r = ClampRatio(p.DefaultRatio);
            layout.Root = new DockSplitNode
            {
                Orientation = orient,
                Ratio = firstIsPane ? r : 1.0f - r,
                First = firstIsPane ? single : center,
                Second = firstIsPane ? center : single
            };
            return;
        }

        layout.Root = new DockSplitNode
        {
            Orientation = DockSplitOrientation.Horizontal,
            Ratio = 0.25f,
            First = layout.Root,
            Second = center
        };
    }

    private bool IsPaneInLayout(string paneId)
    {
        if (layout.ExternalZones.ContainsKey(paneId))
            return true;

        if (FindTabGroupContaining(layout.Root, paneId) is not null)
            return true;

        for (int i = 0; i < layout.Floating.Count; i++)
        {
            if (layout.Floating[i].PaneId == paneId)
                return true;
        }

        return false;
    }

    private void RemovePaneFromTreeAndFloating(string paneId)
    {
        if (layout.ExternalZones.Remove(paneId, out string? externalZoneId) &&
            paneMap.TryGetValue(paneId, out DockPane? externalPane))
        {
            ReleaseFromExternalZone(externalPane, externalZoneId);
            ReattachContentToWorkspace(externalPane);
        }

        for (int i = layout.Floating.Count - 1; i >= 0; i--)
        {
            if (layout.Floating[i].PaneId == paneId)
                layout.Floating.RemoveAt(i);
        }

        layout.Root = RemovePaneRecursive(layout.Root, paneId);
    }

    private static DockLayoutNode? RemovePaneRecursive(DockLayoutNode? node, string paneId)
    {
        if (node is null)
            return null;

        if (node is DockTabGroupNode group)
        {
            int idx = group.PaneIds.IndexOf(paneId);
            if (idx >= 0)
            {
                group.PaneIds.RemoveAt(idx);
                if (group.ActivePaneId == paneId)
                    group.ActivePaneId = group.PaneIds.Count > 0 ? group.PaneIds[Math.Min(idx, group.PaneIds.Count - 1)] : null;
            }

            return group.PaneIds.Count == 0 && !group.IsCenterSlot ? null : group;
        }

        if (node is DockSplitNode split)
        {
            DockLayoutNode? first = RemovePaneRecursive(split.First, paneId);
            DockLayoutNode? second = RemovePaneRecursive(split.Second, paneId);
            if (first is null)
                return second;
            if (second is null)
                return first;

            split.First = first;
            split.Second = second;
            return split;
        }

        return node;
    }

    private static DockLayoutNode? ReplaceNode(DockLayoutNode? root, DockLayoutNode target, DockLayoutNode replacement)
    {
        if (root is null)
            return null;
        if (ReferenceEquals(root, target))
            return replacement;

        if (root is DockSplitNode split)
        {
            split.First = ReplaceNode(split.First, target, replacement)!;
            split.Second = ReplaceNode(split.Second, target, replacement)!;
        }

        return root;
    }

    private static DockTabGroupNode? FindTabGroupContaining(DockLayoutNode? node, string paneId)
    {
        if (node is DockTabGroupNode group)
            return group.PaneIds.Contains(paneId) ? group : null;

        if (node is DockSplitNode split)
            return FindTabGroupContaining(split.First, paneId) ?? FindTabGroupContaining(split.Second, paneId);

        return null;
    }

    private static DockTabGroupNode? FindCenterSlot(DockLayoutNode? node)
    {
        if (node is DockTabGroupNode group)
            return group.IsCenterSlot ? group : null;

        if (node is DockSplitNode split)
            return FindCenterSlot(split.First) ?? FindCenterSlot(split.Second);

        return null;
    }

    private static DockTabGroupNode? FindFirstDockGroup(DockLayoutNode? node)
    {
        if (node is DockTabGroupNode group)
            return !group.IsCenterSlot && group.PaneIds.Count > 0 ? group : null;

        if (node is DockSplitNode split)
            return FindFirstDockGroup(split.First) ?? FindFirstDockGroup(split.Second);

        return null;
    }

    private static string? FindFirstPaneId(DockLayoutNode? node)
    {
        if (node is DockTabGroupNode group)
            return group.PaneIds.Count > 0 ? group.PaneIds[0] : null;

        if (node is DockSplitNode split)
            return FindFirstPaneId(split.First) ?? FindFirstPaneId(split.Second);

        return null;
    }

    private static void CollectPaneIds(DockLayoutNode? node, List<string> target)
    {
        if (node is DockTabGroupNode group)
        {
            for (int i = 0; i < group.PaneIds.Count; i++)
                target.Add(group.PaneIds[i]);
            return;
        }

        if (node is DockSplitNode split)
        {
            CollectPaneIds(split.First, target);
            CollectPaneIds(split.Second, target);
        }
    }

    private static DockLayoutNode? FindLowestCommonAncestor(DockLayoutNode? node, List<string>? paneIds, bool includeCenter)
    {
        if (node is null)
            return null;

        if (node is DockTabGroupNode group)
        {
            if (includeCenter && group.IsCenterSlot)
                return group;

            if (paneIds is not null)
            {
                for (int i = 0; i < paneIds.Count; i++)
                {
                    if (group.PaneIds.Contains(paneIds[i]))
                        return group;
                }
            }

            return null;
        }

        if (node is DockSplitNode split)
        {
            DockLayoutNode? inFirst = FindLowestCommonAncestor(split.First, paneIds, includeCenter);
            DockLayoutNode? inSecond = FindLowestCommonAncestor(split.Second, paneIds, includeCenter);
            if (inFirst is not null && inSecond is not null)
                return split;
            return inFirst ?? inSecond;
        }

        return null;
    }

    private static (DockTabGroupNode Group, DockSplitNode? Parent, bool IsFirst)? FindLeafAndParent(
        DockLayoutNode? node,
        DockSplitNode? parent,
        bool isFirst,
        string paneId)
    {
        if (node is DockTabGroupNode group)
            return group.PaneIds.Contains(paneId) ? (group, parent, isFirst) : null;

        if (node is DockSplitNode split)
            return FindLeafAndParent(split.First, split, true, paneId)
                ?? FindLeafAndParent(split.Second, split, false, paneId);

        return null;
    }

    private DockFloatingState CreateFloatingState(DockPane pane, UIRect? bounds, DockFloatingState? remembered)
    {
        if (bounds is { } explicitRect)
        {
            return new DockFloatingState
            {
                PaneId = pane.Id,
                X = explicitRect.Min.X - arrangedContentRect.Min.X,
                Y = explicitRect.Min.Y - arrangedContentRect.Min.Y,
                Width = MathF.Max(pane.MinSize.X, explicitRect.Width),
                Height = MathF.Max(pane.MinSize.Y + EffectiveHeaderHeight, explicitRect.Height)
            };
        }

        if (remembered is not null)
        {
            var copy = remembered.DeepClone();
            copy.PaneId = pane.Id;
            return copy;
        }

        float w = MathF.Max(pane.MinSize.X, pane.DefaultFloatSize.X);
        float h = MathF.Max(pane.MinSize.Y + EffectiveHeaderHeight, pane.DefaultFloatSize.Y);
        float offset = (layout.Floating.Count % 5) * 24.0f;
        float wsW = arrangedContentRect.Width > 0.0f ? arrangedContentRect.Width : 960.0f;
        float wsH = arrangedContentRect.Height > 0.0f ? arrangedContentRect.Height : 640.0f;

        return new DockFloatingState
        {
            PaneId = pane.Id,
            X = MathF.Max(12.0f, (wsW - w) * 0.5f + offset),
            Y = MathF.Max(12.0f, (wsH - h) * 0.5f - offset),
            Width = w,
            Height = h
        };
    }

    private void ClampAllFloatingToWorkspace()
    {
        if (arrangedContentRect.Width <= 0.0f || arrangedContentRect.Height <= 0.0f)
            return;

        for (int i = 0; i < layout.Floating.Count; i++)
        {
            DockFloatingState fs = layout.Floating[i];
            if (paneMap.TryGetValue(fs.PaneId, out DockPane? pane))
                ClampFloatingState(fs, pane);
        }
    }

    private void ClampFloatingState(DockFloatingState fs, DockPane pane)
    {
        float minW = pane.MinSize.X;
        float minH = pane.MinSize.Y + EffectiveHeaderHeight;

        if (arrangedContentRect.Width <= 0.0f || arrangedContentRect.Height <= 0.0f)
        {
            fs.Width = MathF.Max(minW, fs.Width);
            fs.Height = MathF.Max(minH, fs.Height);
            return;
        }

        float maxW = MathF.Max(1.0f, arrangedContentRect.Width);
        float maxH = MathF.Max(1.0f, arrangedContentRect.Height);

        fs.Width = Math.Clamp(fs.Width, MathF.Min(minW, maxW), maxW);
        fs.Height = Math.Clamp(fs.Height, MathF.Min(minH, maxH), maxH);
        fs.X = Math.Clamp(fs.X, 0.0f, MathF.Max(0.0f, maxW - fs.Width));
        fs.Y = Math.Clamp(fs.Y, 0.0f, MathF.Max(0.0f, maxH - fs.Height));
    }

    private void BringFloatingToFront(string paneId)
    {
        for (int i = 0; i < layout.Floating.Count; i++)
        {
            if (layout.Floating[i].PaneId == paneId)
            {
                if (i < layout.Floating.Count - 1)
                {
                    DockFloatingState item = layout.Floating[i];
                    layout.Floating.RemoveAt(i);
                    layout.Floating.Add(item);
                }
                return;
            }
        }
    }

    private DockLayoutState SanitizeIncomingState(DockLayoutState incoming)
    {
        var result = new DockLayoutState { Version = DockLayoutState.CURRENT_VERSION };
        var seen = new HashSet<string>(StringComparer.Ordinal);

        result.Root = SanitizeNode(incoming.Root, seen);

        foreach (DockFloatingState fs in incoming.Floating)
        {
            if (string.IsNullOrWhiteSpace(fs.PaneId) || !paneMap.ContainsKey(fs.PaneId) || !seen.Add(fs.PaneId))
                continue;
            if (!paneMap[fs.PaneId].CanFloat)
                continue;

            DockFloatingState copy = fs.DeepClone();
            result.Floating.Add(copy);
        }

        foreach (var (paneId, zoneId) in incoming.ExternalZones)
        {
            if (string.IsNullOrWhiteSpace(paneId) || string.IsNullOrWhiteSpace(zoneId))
                continue;
            if (!paneMap.TryGetValue(paneId, out DockPane? extPane) || !extPane.CanDock || !seen.Add(paneId))
                continue;

            result.ExternalZones[paneId] = zoneId;
        }

        foreach (var (paneId, visible) in incoming.Visibility)
        {
            if (paneMap.ContainsKey(paneId))
                result.Visibility[paneId] = visible;
        }

        foreach (string id in seen)
            result.Visibility[id] = true;

        foreach (var (paneId, placement) in incoming.RememberedPlacements)
        {
            if (paneMap.ContainsKey(paneId) && placement is not null)
                result.RememberedPlacements[paneId] = placement.DeepClone();
        }

        return result;
    }

    private DockLayoutNode? SanitizeNode(DockLayoutNode? node, HashSet<string> seen)
    {
        if (node is null)
            return null;

        if (node is DockTabGroupNode group)
        {
            var clean = new DockTabGroupNode { IsCenterSlot = group.IsCenterSlot };
            for (int i = 0; i < group.PaneIds.Count; i++)
            {
                string id = group.PaneIds[i];
                if (paneMap.TryGetValue(id, out DockPane? pane) && pane.CanDock && seen.Add(id))
                    clean.PaneIds.Add(id);
            }

            if (clean.PaneIds.Count == 0 && !clean.IsCenterSlot)
                return null;

            clean.ActivePaneId = group.ActivePaneId is not null && clean.PaneIds.Contains(group.ActivePaneId)
                ? group.ActivePaneId
                : clean.PaneIds.Count > 0 ? clean.PaneIds[0] : null;
            return clean;
        }

        if (node is DockSplitNode split)
        {
            DockLayoutNode? first = SanitizeNode(split.First, seen);
            DockLayoutNode? second = SanitizeNode(split.Second, seen);
            if (first is null)
                return second;
            if (second is null)
                return first;

            return new DockSplitNode
            {
                Orientation = split.Orientation,
                Ratio = ClampRatio(split.Ratio),
                First = first,
                Second = second
            };
        }

        return null;
    }

    private static float ClampRatio(float ratio) =>
        float.IsFinite(ratio) ? Math.Clamp(ratio, 0.05f, 0.95f) : 0.24f;
}
