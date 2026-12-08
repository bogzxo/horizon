using System.Numerics;

using Horizon.Rendering;
using Horizon.UI;

namespace Horizon.UI.Components;

/// <summary>
/// One of a list picked in a palette, narrowed down by what is typed (a piece of it, or the letters starting its words),
/// Enter or one click on a row picks; Escape or an outside press cancels. A command palette and every chooser of a program, Hex's quick
/// open with its prefixes (> for commands, @ for something in the file) among them. It's a card hanging under the top of
/// the window, Spotlight's, a box to type in with the title written in it until something is, the list under a hairline,
/// and the line about what can be typed quietly at the bottom. A choice written <c>"Menu: What it does   (Ctrl+K)"</c> is shown
/// with the menu quiet in front and the keys as keycaps along the right.
/// <para>
/// Given a <see cref="UIRecentList"/> the ones picked last go over the rest (the ones that are still choices and match
/// what is typed), thinner and a colour of their own (<see cref="ListBox.Lead"/>), and what is picked is remembered in
/// it. Only for the list the dialog started with, a prefix's list is a list of its own.
/// </para>
/// </summary>
public static partial class UIChooser
{
    private const float WIDTH = 640.0f, BOX_HEIGHT = 40.0f, BOX_TEXT = 0.18f, TEXT = 0.15f, HINT_TEXT = 0.14f;

    // How far in from the card's edge the line along the bottom is written, where the rows' text starts
    private const float HINT_INSET = 12.0f;
    private const int ROWS = 12, MOST = 300;

    /// <param name="shortestFirst">Whether what is left is put shortest first, the nearest to what was typed for a file's name.</param>
    /// <param name="prefixed">
    /// Other lists for what is typed starting with a character of their own, null for the list the dialog started with.
    /// The rest of what is typed narrows them down.
    /// </param>
    /// <param name="typed">What's in the box as it opens, ":" for the lines of a file, the way VS Code's Ctrl+G opens.</param>
    public static UIDialog Show(UIModule module, string title, string message, List<(string Text, Action Picked)> choices,
        string placeholder = "a few letters", bool shortestFirst = false, Func<char, List<(string Text, Action Picked)>?>? prefixed = null,
        UIRecentList? recent = null, string typed = "") =>
        Show(module, title, message, Rows(choices), placeholder, shortestFirst,
            prefixed is null ? null : prefix => prefixed(prefix) is { } some ? Rows(some) : null, recent, typed);

    /// <summary>Rows written the old way, <c>"File: Save   (Ctrl+S)"</c>, as rows in their parts (<see cref="UIChoice.Of"/>).</summary>
    public static List<UIChoice> Rows(List<(string Text, Action Picked)> choices) => [.. choices.Select(choice => UIChoice.Of(choice.Text, choice.Picked))];

    /// <summary>
    /// The chooser of rows in their parts, the menu quiet in front, a symbol, a folder or an author dim after, keys as
    /// keycaps, and the letters typed lit up in the accent. Rows are told apart, narrowed down and remembered by their
    /// <see cref="UIChoice.Id"/>.
    /// </summary>
    /// <param name="searched">
    /// The lists that are searched off the UI thread for what is typed rather than narrowed down (see
    /// <see cref="UIChoiceSearch"/>), by their prefix, '\0' for the one the dialog started with. Null for one that isn't.
    /// </param>
    public static UIDialog Show(UIModule module, string title, string message, List<UIChoice> choices,
        string placeholder = "a few letters", bool shortestFirst = false, Func<char, List<UIChoice>?>? prefixed = null,
        UIRecentList? recent = null, string typed = "", Func<char, UIChoiceSearch?>? searched = null, Action? escaped = null, string chosen = "",
        Func<string, UIChoice?>? inlineEvaluate = null)
    {
        string[] texts = [];
        var byText = new Dictionary<string, UIChoice>();
        char showing = '￿';
        bool baseIconRoom = false;
        string? inlineId = null;
        UIChoice? replacedInlineChoice = null;
        ListBox list = null!;
        Label nothing = null!;
        UIDialog shown = null!;

        // The search of the list that's showing, when it's searched, the one going, what it's for and whether Enter was
        // pressed before it came back (it picks the best of what comes back then, the way it would have had it been quick)
        UIChoiceSearch? search = null;
        Task<List<UIChoice>>? looking = null;
        CancellationTokenSource? stopLooking = null;
        string lookingFor = string.Empty;
        bool pickWhenFound = false;

        void ClearInline()
        {
            if (inlineId is not { } previousId)
                return;

            if (replacedInlineChoice is { } previousChoice)
                byText[previousId] = previousChoice;
            else
                byText.Remove(previousId);

            inlineId = null;
            replacedInlineChoice = null;
            list.IconRoom = baseIconRoom;
        }

        // Prepends an inline evaluated result at row 0 for non-empty unprefixed queries without leaking stale entries.
        void ApplyInlineEvaluate(string query, string[] items, int leadCount)
        {
            ClearInline();

            Func<string, UIChoice?>? evaluator = inlineEvaluate ?? OnInlineEvaluate;
            UIChoice? inlineChoice = showing == '\0' && query.Trim().Length > 0
                ? evaluator?.Invoke(query)
                : null;
            if (inlineChoice is null)
            {
                list.Lead = leadCount;
                list.Items = items;
                return;
            }

            string id = inlineChoice.Id;
            if (byText.TryGetValue(id, out UIChoice? existing))
                replacedInlineChoice = existing;
            byText[id] = inlineChoice;
            inlineId = id;
            list.IconRoom = baseIconRoom || inlineChoice.Icon.Length > 0;

            int existingIndex = Array.IndexOf(items, id);
            if (existingIndex < 0)
            {
                string[] merged = new string[items.Length + 1];
                merged[0] = id;
                Array.Copy(items, 0, merged, 1, items.Length);
                list.Items = merged;
                list.Lead = leadCount > 0 ? leadCount + 1 : 1;
            }
            else
            {
                string[] merged = new string[items.Length];
                merged[0] = id;
                if (existingIndex > 0)
                    Array.Copy(items, 0, merged, 1, existingIndex);
                if (existingIndex + 1 < items.Length)
                    Array.Copy(items, existingIndex + 1, merged, existingIndex + 1, items.Length - existingIndex - 1);
                list.Items = merged;
                list.Lead = leadCount > 0 ? (existingIndex < leadCount ? leadCount : leadCount + 1) : 1;
            }
        }

        // The list that is being narrowed down, the one the dialog started with or another for a prefix
        void Use(char prefix, List<UIChoice> from)
        {
            showing = prefix;
            inlineId = null;
            replacedInlineChoice = null;
            byText.Clear();
            foreach (UIChoice choice in from)
                byText.TryAdd(choice.Id, choice);
            texts = [.. byText.Keys];
            baseIconRoom = byText.Values.Any(choice => choice.Icon.Length > 0);
            list.IconRoom = baseIconRoom;
        }

        void PickChosen()
        {
            if (list.Index < 0 || list.Index >= list.Items.Length || !byText.TryGetValue(list.Items[list.Index], out UIChoice? picked))
                return;
            if (picked.Header)
                return;

            // Remembered before it runs, what it runs might well open another chooser
            if (showing == '\0' && !string.Equals(list.Items[list.Index], inlineId, StringComparison.Ordinal))
                recent?.Remember(list.Items[list.Index]);
            picked.Picked();
        }

        // What is left for what was typed, the ones picked last first when it's the list the dialog started with
        void Narrow(string query)
        {
            ClearInline();

            // The best matches first, what starts with what was typed, then what has a word starting with it, then what has
            // it whole, then the first letters of its words, then the letters in a few pieces. Dusk's "dawn" had Dawn, the
            // editor under a command that only had the letters
            // A group's heading is there only while nothing is typed, and the rows come in the order they were given
            bool nothingTyped = query.Trim().Length == 0;
            // A pinned row stays at the end whatever is typed, so it is left out here and put back after
            var ranked = texts.Where(text => byText.TryGetValue(text, out UIChoice? kind) && (kind.Header || kind.Pinned) ? kind.Header && nothingTyped : Matches(text, query)).Select(text => (Text: text, Rank: Rank(text, query))).ToList();

            // The letters only in a few pieces are kept for when nothing has more of it than that, "close" listed
            // Trigger Completion under Close and Close All
            int best = ranked.Count > 0 ? ranked.Min(pair => pair.Rank) : 0;
            // A demoted row (a download not on the disk) comes after every other whatever it matches
            var ordered = ranked.Where(pair => best >= LOOSE || pair.Rank < LOOSE)
                .OrderBy(pair => byText.TryGetValue(pair.Text, out UIChoice? kind) && kind.Demoted ? 1 : 0).ThenBy(pair => pair.Rank);

            // Files, a backup or a picture after the code as good as it, a short a.bak sat over Program.cs
            if (shortestFirst && showing == '\0')
                ordered = ordered.ThenBy(pair => Leftover(pair.Text)).ThenBy(pair => Path.GetFileName(pair.Text).Length);

            // the shorter one goes first between two as good, nothing typed keeps the list's own order
            if (query.Trim().Length > 0)
                ordered = ordered.ThenBy(pair => SaidOf(pair.Text).Length);
            var left = ordered.Select(pair => pair.Text);

            string[] lead = showing == '\0' && recent is not null
                ? [.. recent.Items.Where(text => byText.ContainsKey(text) && Matches(text, query))]
                : [];
            list.Query = query;
            string[] pinned = [.. texts.Where(text => byText.TryGetValue(text, out UIChoice? kind) && kind.Pinned)];
            string[] items = lead.Length == 0 ? [.. left.Take(MOST), .. pinned] : [.. lead, .. left.Where(text => !lead.Contains(text)).Take(MOST), .. pinned];
            ApplyInlineEvaluate(query, items, lead.Length);
            if (inlineId is not null)
                list.Choose(0);
            else if (list.Items.Length > 0 && list.NextChoosable(0, 1) is >= 0 and var first)
                list.Choose(first);

            // The card as tall as what's left and no taller, Spotlight's, and a line saying so when nothing is
            list.Rows = Math.Clamp(list.Items.Length, 1, ROWS);
            list.Visible = list.Items.Length > 0;
            nothing.Visible = !list.Visible;
            nothing.Text = query.Trim().Length > 0 ? $"Nothing matches \"{query.Trim()}\"" : "Nothing to pick from here";
        }

        // Cancels and disposes the active search CancellationTokenSource so no CTS leaks on replacement, completion, or close
        void CancelSearch()
        {
            looking = null;
            if (stopLooking is { } previous)
            {
                stopLooking = null;
                previous.Cancel();
                previous.Dispose();
            }
        }

        // A searched list asked again for what's typed now, the last search let go of. What it found stays up until the
        // new one comes back, so the rows don't blink away between two keys
        void Search(string query)
        {
            CancelSearch();
            stopLooking = new CancellationTokenSource();
            CancellationToken token = stopLooking.Token;
            UIChoiceSearch asked = search!;
            lookingFor = query;
            looking = Task.Run(() =>
            {
                try
                {
                    return asked(query, token);
                }
                finally
                {
                    // It's taken in on the next tick, which an idle window wouldn't have for a while
                    Horizon.Engine.GameEngine.Instance?.WindowManager.Wake();
                }
            }, token);

            if (list.Items.Length == 0)
            {
                nothing.Text = query.Trim().Length > 0 ? LOOKING : TYPE_SOMETHING;
                nothing.Visible = true;
            }
        }

        // What a search came back with, put up in the order it came, every tick while one is going (a look at a field,
        // nothing made)
        void TakeFound()
        {
            if (looking is not { IsCompleted: true } done)
                return;

            looking = null;
            if (stopLooking is { } completedCts)
            {
                stopLooking = null;
                completedCts.Dispose();
            }
            if (!done.IsCompletedSuccessfully)
                return;

            inlineId = null;
            replacedInlineChoice = null;
            byText.Clear();
            foreach (UIChoice choice in done.Result)
                byText.TryAdd(choice.Id, choice);
            texts = [.. byText.Keys];
            baseIconRoom = byText.Values.Any(choice => choice.Icon.Length > 0);
            list.IconRoom = baseIconRoom;
            list.Query = lookingFor;
            ApplyInlineEvaluate(lookingFor, [.. texts.Take(MOST)], 0);
            if (list.Items.Length > 0) list.Choose(0);
            list.Visible = list.Items.Length > 0;
            nothing.Visible = !list.Visible;
            nothing.Text = lookingFor.Trim().Length > 0 ? $"Nothing matches \"{lookingFor.Trim()}\"" : TYPE_SOMETHING;

            if (pickWhenFound)
            {
                pickWhenFound = false;
                if (shown.IsOpen && list.Items.Length > 0)
                {
                    shown.Close();
                    PickChosen();
                }
            }
        }

        // The title is what the box says until something's typed, the line about it goes quietly along the bottom
        shown = UIDialog.ShowPalette(module, title, new DialogChoice("Go", PickChosen), new DialogChoice("Cancel", escaped is null ? null : () =>
        {
            // Only escape goes back, a press outside is a dismissal
            if (!shown.CancelledOutside)
                escaped();
        }));
        shown.InternalClosed = CancelSearch;
        Vector4 edge = module.Compositor.Skin?.BorderColor ?? new Vector4(1.0f, 1.0f, 1.0f, 0.1f);
        var picking = shown.Body.Add(new ChooserPanel { Spacing = 6.0f, Owner = shown });
        TextBox box = picking.Add(new TextBox
        {
            Size = new Vector2(WIDTH, BOX_HEIGHT),
            Padding = new UIEdges(10.0f, 6.0f, 10.0f, 6.0f),
            Placeholder = title.Length > 0 ? title : placeholder,
            TextScale = BOX_TEXT,
            MaxLength = 400,
            Bare = true,
            LeadIcon = "search"
        });
        Panel divider = picking.Add(new Panel { Size = new Vector2(WIDTH, 1.0f), Color = edge });
        list = picking.Add(new ListBox { Size = new Vector2(WIDTH, 0.0f), Rows = ROWS, TextScale = TEXT, Plain = true, ActivateOnClick = true, Choice = id => byText.GetValueOrDefault(id),
            Inert = id => byText.TryGetValue(id, out UIChoice? row) && row.Header });
        nothing = picking.Add(new Label { TextScale = TEXT, Align = Origin.Center, Size = new Vector2(WIDTH, 64.0f), Visible = false, Color = module.Compositor.Skin?.DimTextColor });
        // What the highlighted row would do, under the list while any row has something to say of it
        Panel? previewBox = null;
        Label? preview = null;
        string? previewOf = null;
        if (choices.Exists(choice => choice.Preview.Length > 0))
        {
            previewBox = picking.Add(new Panel { Size = new Vector2(WIDTH, 0.0f), Padding = new UIEdges(HINT_INSET, 6.0f, HINT_INSET, 2.0f), Anchor = Origin.Left, Visible = false });
            preview = previewBox.Add(new Label { Markdown = true, TextScale = HINT_TEXT, Wrap = true, Size = new Vector2(WIDTH - HINT_INSET * 2.0f, 0.0f), Align = Origin.TopLeft });
        }

        // The preview of the row that's highlighted now, looked at every tick and only changed when the row did
        void ShowPreview()
        {
            if (preview is null || previewBox is null)
                return;

            string? id = list.Visible && list.Index >= 0 && list.Index < list.Items.Length ? list.Items[list.Index] : null;
            if (ReferenceEquals(id, previewOf))
                return;

            previewOf = id;
            preview.Text = id is not null && byText.TryGetValue(id, out UIChoice? row) ? row.Preview : string.Empty;
            previewBox.Visible = preview.Text.Length > 0;
        }

        // The line along the bottom in from the card's edge as far as the rows' text is. A label writes over the whole of its
        // bounds, its padding only made it bigger, and the line sat hard against the edge of the glass
        Panel? foot = null;
        Label? hint = null;
        if (message.Length > 0)
        {
            foot = picking.Add(new Panel { Size = new Vector2(WIDTH, 0.0f), Padding = new UIEdges(HINT_INSET, 4.0f, HINT_INSET, 2.0f), Anchor = Origin.Left });
            hint = foot.Add(new Label { Text = message, TextScale = HINT_TEXT, Wrap = true, Size = new Vector2(WIDTH - HINT_INSET * 2.0f, 0.0f), Align = Origin.TopLeft, Color = module.Compositor.Skin?.DimTextColor });
        }

        // Work in module units, so the same chooser also fits an enlarged UI or a narrow editor.
        // Keep the list scrollable instead of shrinking text or letting the card leave the window.
        float fittedWidth = -1.0f;
        void Fit()
        {
            float width = MathF.Min(WIDTH, MathF.Max(1.0f, module.Frame.Width - 48.0f));
            if (width != fittedWidth)
            {
                fittedWidth = width;
                box.Size = new Vector2(width, BOX_HEIGHT);
                divider.Size = new Vector2(width, 1.0f);
                list.Size = new Vector2(width, 0.0f);
                nothing.Size = new Vector2(width, 64.0f);
                if (previewBox is not null && preview is not null)
                {
                    previewBox.Size = new Vector2(width, 0.0f);
                    preview.Size = new Vector2(MathF.Max(1.0f, width - HINT_INSET * 2.0f), 0.0f);
                }
                if (foot is not null && hint is not null)
                {
                    foot.Size = new Vector2(width, 0.0f);
                    hint.Size = new Vector2(MathF.Max(1.0f, width - HINT_INSET * 2.0f), 0.0f);
                }
            }
            float rowHeight = MathF.Max(1.0f, list.RowHeightSeen > 0.0f ? list.RowHeightSeen : 32.0f);
            float footerHeight = (foot is not null ? MathF.Max(32.0f, foot.DesiredSize.Y) : 0.0f) + (previewBox is { Visible: true } ? previewBox.DesiredSize.Y : 0.0f);
            int rows = Math.Max(1, (int)((module.Frame.Height - UIDialog.PaletteDrop - 24.0f - BOX_HEIGHT - 26.0f - footerHeight) / rowHeight));
            int fittedRows = Math.Clamp(list.Items.Length, 1, Math.Min(ROWS, rows));
            if (list.Rows != fittedRows)
            {
                list.Rows = fittedRows;
                list.Index = list.Index; // Keep the selection visible when fewer rows fit.
            }
        }
        long updateTick = 0;
        long quickLookTick = -1;

        bool TriggerQuickLook()
        {
            if (OnQuickLook is not { } quickLook || !shown.IsOpen)
                return false;
            if (list.Index < 0 || list.Index >= list.Items.Length
                || !byText.TryGetValue(list.Items[list.Index], out UIChoice? selected)
                || selected.Header)
                return false;

            quickLook(selected, shown.Card.Bounds);
            return true;
        }

        picking.OnFit = () =>
        {
            updateTick++;
            TakeFound();
            ShowPreview();
            Fit();

            if (OnQuickLook is not null
                && shown.IsOpen
                && Horizon.Engine.GameEngine.Instance?.Input?.Keyboard is { } keyboard
                && (keyboard.DownRegardless(Horizon.Input.Key.AltLeft) || keyboard.DownRegardless(Horizon.Input.Key.AltRight))
                && keyboard.PressedRegardless(Horizon.Input.Key.Space)
                && quickLookTick != updateTick)
            {
                quickLookTick = updateTick;
                TriggerQuickLook();
            }
        };

        // A list that's searched starts with what it was handed (the files picked last, say) until something's typed
        search = searched?.Invoke('\0');
        Use('\0', choices);
        Narrow(string.Empty);
        if (search is not null && choices.Count == 0)
            Search(string.Empty);
        Fit();

        box.OnChanged = typed =>
        {
            char prefix = typed.Length > 0 && (searched?.Invoke(typed[0]) is not null || prefixed?.Invoke(typed[0]) is not null) ? typed[0] : '\0';
            if (prefix != showing)
            {
                search = searched?.Invoke(prefix);
                Use(prefix, search is not null ? [] : prefix == '\0' ? choices : prefixed!(prefix)!);

                // The rows of the list before aren't this one's, nothing's up until the search comes back
                if (search is not null)
                {
                    list.Items = [];
                    list.Visible = false;
                }
            }

            string query = prefix == '\0' ? typed : typed[1..];
            if (search is not null && (query.Length > 0 || prefix != '\0' || choices.Count == 0))
            {
                Search(query);
            }
            else
            {
                // Back to what the dialog started with, a search that's still going has nothing to say about it
                CancelSearch();
                if (search is not null)
                    Use(prefix, choices);
                Narrow(query);
            }

            Fit();
        };
        box.OnSubmitted = _ =>
        {
            // Typed and Enter pressed before the search came back, the best of what it comes back with is picked
            if (shown.IsOpen && looking is not null)
            {
                pickWhenFound = true;
                return;
            }

            if (!shown.IsOpen || list.Index < 0 || list.Index >= list.Items.Length)
                return;
            shown.Close();
            PickChosen();
        };

        // Started with something typed, it's narrowed down to that at once
        if (typed.Length > 0)
        {
            box.Text = typed;
            box.OnChanged(typed);
        }

        // Quick Look: Alt+Space always triggers when hooked; plain Space triggers only when the filter box is empty
        box.TakeKey = character =>
        {
            if (OnQuickLook is null)
                return false;

            bool altDown = Horizon.Engine.GameEngine.Instance?.Input?.Keyboard is { } kb
                && (kb.DownRegardless(Horizon.Input.Key.AltLeft) || kb.DownRegardless(Horizon.Input.Key.AltRight));

            if (altDown && character is ' ' or '\u00A0')
            {
                if (quickLookTick != updateTick)
                {
                    quickLookTick = updateTick;
                    TriggerQuickLook();
                }
                return true;
            }

            if (character == ' ' && box.Text.Length == 0)
                return TriggerQuickLook();

            return false;
        };

        // The arrows and the pages go up and down the list while the box has the keyboard
        box.OnKey = key =>
        {
            int step = key switch
            {
                UIKeyboard.UP or UIKeyboard.SELECT_UP => -1,
                UIKeyboard.DOWN or UIKeyboard.SELECT_DOWN => 1,
                UIKeyboard.PAGE_UP or UIKeyboard.SELECT_PAGE_UP => -Math.Max(1, list.Rows - 1),
                UIKeyboard.PAGE_DOWN or UIKeyboard.SELECT_PAGE_DOWN => Math.Max(1, list.Rows - 1),
                _ => 0
            };
            if (step != 0 && list.Items.Length > 0
                && list.NextChoosable(Math.Clamp(list.Index + step, 0, list.Items.Length - 1), step) is >= 0 and var stepped)
                list.Choose(stepped);

            // The key to star the highlighted row, or unstar it
            if (key == UIKeyboard.TOGGLE_STAR && list.Index >= 0 && list.Index < list.Items.Length
                && byText.TryGetValue(list.Items[list.Index], out UIChoice? starring) && starring.OnStar is { } toggle)
                toggle();

            // Control with enter: the row picked and its second action, when it has one
            if (key == UIKeyboard.PICK_AND_OPEN && shown.IsOpen && list.Index >= 0 && list.Index < list.Items.Length
                && byText.TryGetValue(list.Items[list.Index], out UIChoice? also) && !also.Header && also.PickedAlso is { } alsoDo)
            {
                shown.Close();
                also.Picked();
                alsoDo();
            }
        };
        list.OnActivated = _ =>
        {
            if (!shown.IsOpen) return;
            module.Compositor.FinishChooserClick(list);
            shown.Close();
            PickChosen();
        };

        // The row to start on, when it's still there after what's typed (a list shown again after a star, the way it was)
        if (chosen.Length > 0 && list.Visible && Array.IndexOf(list.Items, chosen) is >= 0 and var at)
            list.Choose(at);

        Snapshot = () => (box.Text, list.Index >= 0 && list.Index < list.Items.Length ? list.Items[list.Index] : string.Empty);
        box.Focus();
        return shown;
    }

    /// <summary>
    /// Optional Quick Look handler invoked with the highlighted choice and dialog card bounds when Alt+Space is pressed,
    /// or when Space is pressed while the filter box is empty.
    /// </summary>
    public static Action<UIChoice, UIRect>? OnQuickLook { get; set; }

    /// <summary>
    /// Optional inline evaluator invoked for non-empty unprefixed queries to prepend a live result row at index 0.
    /// </summary>
    public static Func<string, UIChoice?>? OnInlineEvaluate { get; set; }

    /// <summary>
    /// What is typed in the chooser shown last and the id of the row highlighted in it, for a row's star to show the list again
    /// as it was (the filter and the row kept) rather than from the start.
    /// </summary>
    public static Func<(string Typed, string Chosen)>? Snapshot { get; private set; }

    private sealed class ChooserPanel : StackPanel
    {
        private const float HEIGHT_RESPONSE = 0.20f;
        private const float HEIGHT_DAMPING = 0.96f;
        private const float HEIGHT_EPSILON = 0.25f;

        internal Action? OnFit;
        internal UIDialog? Owner;
        private UISpring heightSpring;
        private bool heightReady;

        protected override bool ClipsChildren => !heightSpring.IsSettled;

        protected internal override bool LaysOutMoving => base.LaysOutMoving || !heightSpring.IsSettled;

        protected override Vector2 Measure(Skinning.UISkin skin)
        {
            Vector2 measured = base.Measure(skin);
            if (!heightReady || !Drawing.UIDrawList.Motion || MotionSpeed <= 0.0f)
            {
                heightSpring.Snap(measured.Y);
                heightReady = true;
                return measured;
            }

            heightSpring.SetTarget(measured.Y);
            return measured with { Y = MathF.Max(1.0f, MathF.Round(heightSpring.Value)) };
        }

        protected override void Arrange(UIRect content)
        {
            // Keep children top-anchored from content.Max.Y at their natural heights so rows and preview
            // reveal cleanly under the animated clip without squishing.
            base.Arrange(content);
        }

        protected override void Update(float dt)
        {
            base.Update(dt);
            OnFit?.Invoke();

            if (!heightReady)
                return;

            if (!Drawing.UIDrawList.Motion || MotionSpeed <= 0.0f)
            {
                heightSpring.Snap(heightSpring.Target);
                return;
            }

            if (!heightSpring.IsSettled)
            {
                bool moving = heightSpring.Step(dt, response: HEIGHT_RESPONSE, dampingRatio: HEIGHT_DAMPING, speedScale: MotionSpeed, positionEpsilon: HEIGHT_EPSILON);
                if (moving && Owner is { IsOpen: true })
                    Horizon.Engine.GameEngine.Instance?.WindowManager?.RequestSmooth();
            }
        }
    }

    /// <summary>
    /// A choice in the three parts the list shows, <c>"File: Save   (Ctrl+S)"</c> as File quiet in front, Save, and Ctrl+S as
    /// keycaps. A path isn't taken for a menu, the colon after a drive letter has no space after it.
    /// </summary>
    public static (string Quiet, string Text, string Keys) Columns(string text)
    {
        string keys = string.Empty;
        int open = text.LastIndexOf("   (", StringComparison.Ordinal);
        if (open > 0 && text.EndsWith(')'))
        {
            keys = text[(open + 4)..^1];
            text = text[..open];
        }

        string quiet = string.Empty;
        int colon = text.IndexOf(": ", StringComparison.Ordinal);
        if (colon > 0 && colon <= 32 && text.AsSpan(0, colon).IndexOfAny('/', '\\') < 0)
        {
            quiet = text[..colon];
            text = text[(colon + 2)..];
        }

        return (quiet, text, keys);
    }

    // What a choice says, the middle of its Columns, found in place for Rank, which asks it of every choice every key
    private static ReadOnlySpan<char> SaidOf(string text)
    {
        ReadOnlySpan<char> said = text;
        int open = text.LastIndexOf("   (", StringComparison.Ordinal);
        if (open > 0 && text.EndsWith(')'))
            said = said[..open];

        int colon = said.IndexOf(": ", StringComparison.Ordinal);
        if (colon > 0 && colon <= 32 && said[..colon].IndexOfAny('/', '\\') < 0)
            said = said[(colon + 2)..];
        return said;
    }

    // The rank of a choice that only has the letters typed in a few pieces each starting a word, see Rank
    private const int LOOSE = 5;

    // How many pieces the letters can be in before it's just letters scattered about. "stop" ran Selection Move Line Up
    private const int MOST_RUNS = 3;

    /// <summary>
    /// How well a choice matches what was typed, lower better. 0 when what it does starts with it, 1 when a word of it
    /// does, 2 when it's in there whole, 3 when the menu it's in has it, 4 when the letters start its words, 5 for the
    /// letters in a few pieces that start words.
    /// </summary>
    public static int Rank(string text, string typed)
    {
        string query = typed.Trim();
        if (query.Length == 0)
            return 0;

        ReadOnlySpan<char> said = SaidOf(text);
        if (said.StartsWith(query, StringComparison.OrdinalIgnoreCase))
            return 0;

        for (int at = said.IndexOf(query, StringComparison.OrdinalIgnoreCase); at >= 0;)
        {
            if (at == 0 || !char.IsLetterOrDigit(said[at - 1]))
                return 1;
            int further = said[(at + 1)..].IndexOf(query, StringComparison.OrdinalIgnoreCase);
            at = further < 0 ? -1 : at + 1 + further;
        }

        if (said.Contains(query, StringComparison.OrdinalIgnoreCase))
            return 2;
        if (text.Contains(query, StringComparison.OrdinalIgnoreCase))
            return 3;
        return Initials(text, query) ? 4 : LOOSE;
    }

    /// <summary>
    /// Whether the text has what was typed in it, or the letters typed each start a word of it ("ssl" for Select Show
    /// Lines), or the letters are in it in a few pieces with every piece after the first starting a word.
    /// </summary>
    public static bool Matches(string text, string typed)
    {
        string query = typed.Trim();
        if (query.Length == 0 || text.Contains(query, StringComparison.OrdinalIgnoreCase))
            return true;

        return Initials(text, query) || FewRuns(text, query);
    }

    // Whether a word of the text starts at that spot, after a space or a separator or where camel case goes up a letter
    private static bool WordStart(string text, int at)
    {
        if (at == 0)
            return true;

        char before = text[at - 1];
        return before is ' ' or '/' or '\\' or '.' or '_' or '-' or ':' or '(' || (char.IsLower(before) && char.IsUpper(text[at]));
    }

    private static bool Same(char a, char b) => char.ToUpperInvariant(a) == char.ToUpperInvariant(b);

    // Whether every letter typed lands on the start of a word, in order, spaces typed don't count
    private static bool Initials(string text, string typed)
    {
        int at = 0;
        foreach (char letter in typed)
        {
            if (char.IsWhiteSpace(letter))
                continue;

            while (at < text.Length && !(Same(text[at], letter) && WordStart(text, at)))
                at++;
            if (at == text.Length)
                return false;
            at++;
        }

        return true;
    }

    // Whether the letters typed are in the text in order in no more than MOST_RUNS pieces, the first anywhere and the
    // rest each starting a word. runs[t] is the fewest pieces it takes with the letter so far landing at t
    private static bool FewRuns(string text, string typed)
    {
        // Asked of every choice that doesn't have what was typed whole, every key, so nothing is allocated for a short
        // choice: the letters, the text in capitals and the two rows of counts are on the stack, a long one borrows them.
        // Each letter is put in capitals once here, rather than once for every letter typed in the walk below
        int[]? rentedRuns = null;
        char[]? rentedChars = null;
        try
        {
            int chars = typed.Length + text.Length;
            Span<char> buffer = chars <= 384 ? stackalloc char[chars] : rentedChars = System.Buffers.ArrayPool<char>.Shared.Rent(chars);
            Span<char> letters = buffer[..typed.Length];
            int count = 0;
            foreach (char letter in typed)
            {
                if (!char.IsWhiteSpace(letter))
                    letters[count++] = char.ToUpperInvariant(letter);
            }
            if (count == 0)
                return true;
            if (count > text.Length)
                return false;

            Span<char> upper = buffer.Slice(typed.Length, text.Length);
            for (int t = 0; t < text.Length; t++)
                upper[t] = char.ToUpperInvariant(text[t]);

            Span<int> both = text.Length <= 256 ? stackalloc int[text.Length * 2] : rentedRuns = System.Buffers.ArrayPool<int>.Shared.Rent(text.Length * 2);
            return FewRuns(text, upper, letters[..count], both[..text.Length], both.Slice(text.Length, text.Length));
        }
        finally
        {
            if (rentedRuns is not null)
                System.Buffers.ArrayPool<int>.Shared.Return(rentedRuns);
            if (rentedChars is not null)
                System.Buffers.ArrayPool<char>.Shared.Return(rentedChars);
        }
    }

    // The walk itself, the text and the letters typed both in capitals
    private static bool FewRuns(string text, ReadOnlySpan<char> upper, ReadOnlySpan<char> letters, Span<int> runs, Span<int> next)
    {
        const int NONE = int.MaxValue / 2;
        for (int t = 0; t < text.Length; t++)
            runs[t] = upper[t] == letters[0] ? 1 : NONE;

        for (int i = 1; i < letters.Length; i++)
        {
            // the fewest pieces for the last letter anywhere before t, for a new piece starting at t
            int fewest = NONE, leastNext = NONE;
            for (int t = 0; t < text.Length; t++)
            {
                int best = NONE;
                if (upper[t] == letters[i])
                {
                    if (t > 0)
                        best = runs[t - 1];
                    if (WordStart(text, t))
                        best = Math.Min(best, fewest + 1);
                }

                next[t] = best;
                leastNext = Math.Min(leastNext, best);
                fewest = Math.Min(fewest, runs[t]);
            }

            // A count is never fewer than the fewest of the letter before, so once every one is past the most it stays so
            if (leastNext > MOST_RUNS)
                return false;

            Span<int> swap = runs;
            runs = next;
            next = swap;
        }

        int least = NONE;
        foreach (int pieces in runs)
            least = Math.Min(least, pieces);
        return least <= MOST_RUNS;
    }
}
