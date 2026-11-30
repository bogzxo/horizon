using System.Numerics;

using Horizon.Input;
using Horizon.Platform;
using Horizon.Platform.Desktop;

namespace Horizon.Tests.Platform;

/// <summary>
/// Unit tests for Wave 1B native macOS bridge abstractions, cross-platform facades, Force Touch / Rotation input
/// handling, pure macOS helper rules, and safe non-macOS / unbundled no-op fallbacks.
/// </summary>
[Collection("UI focus restoration")]
public class MacNativeBridgesTests
{
    [Theory]
    [InlineData("public.tiff,public.png", "public.png")]
    [InlineData("public.png,public.tiff", "public.png")]
    [InlineData("public.file-url,public.tiff", "public.tiff")]
    [InlineData("public.file-url,public.jpeg", null)]
    [InlineData("", null)]
    public void Mac_picture_paste_prefers_png_and_can_convert_tiff(string types, string? expected)
    {
        Assert.Equal(expected, MacClipboard.PictureType(types.Split(',', StringSplitOptions.RemoveEmptyEntries)));
    }

    [Fact]
    public void PlatformAppearance_defaults_to_safe_noop_and_forwards_accessibility_and_events()
    {
        using (PlatformAppearance.UseForTesting(null))
        {
            Assert.False(PlatformAppearance.IsDark);
            Assert.Null(PlatformAppearance.Accent);
            Assert.False(PlatformAppearance.ReduceMotion);
            Assert.False(PlatformAppearance.ReduceTransparency);
            Assert.False(PlatformAppearance.IncreaseContrast);
            Assert.False(PlatformAppearance.DifferentiateWithoutColor);
        }

        var fake = new FakeAppearance
        {
            IsDark = true,
            Accent = (0.2f, 0.5f, 0.9f),
            ReduceMotion = true,
            ReduceTransparency = true,
            IncreaseContrast = true,
            DifferentiateWithoutColor = true
        };

        int changes = 0;
        Action onChanged = () => changes++;
        PlatformAppearance.Changed += onChanged;
        try
        {
            using (PlatformAppearance.UseForTesting(fake))
            {
                Assert.True(PlatformAppearance.IsDark);
                Assert.Equal((0.2f, 0.5f, 0.9f), PlatformAppearance.Accent);
                Assert.True(PlatformAppearance.ReduceMotion);
                Assert.True(PlatformAppearance.ReduceTransparency);
                Assert.True(PlatformAppearance.IncreaseContrast);
                Assert.True(PlatformAppearance.DifferentiateWithoutColor);

                fake.RaiseChanged();
                Assert.Equal(1, changes);
            }

            // Detached fake must no longer forward changes.
            fake.RaiseChanged();
            Assert.Equal(1, changes);
        }
        finally
        {
            PlatformAppearance.Changed -= onChanged;
        }
    }

    [Theory]
    [InlineData(6L, null, true)]
    [InlineData(1L, null, false)]
    [InlineData(null, -1L, true)]
    [InlineData(6L, 4L, false)]
    [InlineData(null, null, false)]
    public void MacAppearanceRules_IsGraphite_handles_aqua_variant_and_accent_color(long? aquaVariant, long? accentColor, bool expected)
    {
        Assert.Equal(expected, MacAppearanceRules.IsGraphite(aquaVariant, accentColor));
    }

    [Fact]
    public async Task PlatformDialogs_defaults_OpenFiles_to_single_OpenFile_and_ConfirmAlert_to_false()
    {
        using (PlatformDialogs.UseForTesting(null))
        {
            Assert.False(PlatformDialogs.IsSupported);
            Assert.Null(await PlatformDialogs.OpenFile("Open", "", []));
            Assert.Null(await PlatformDialogs.OpenFiles("Open Many"));
            Assert.Null(await PlatformDialogs.OpenFolder("Folder", ""));
            Assert.Null(await PlatformDialogs.SaveFile("Save", "", "a.txt", []));
            Assert.False(await PlatformDialogs.ConfirmAlert("Delete", "Are you sure?", critical: true));
        }

        IPlatformDialogs minimal = new MinimalDialogs("/tmp/example.hor");
        using (PlatformDialogs.UseForTesting(minimal))
        {
            Assert.True(PlatformDialogs.IsSupported);

            string[]? files = await PlatformDialogs.OpenFiles("Open", "/tmp", [new FileFilter("Layouts", "*.hor;*.json")]);
            Assert.NotNull(files);
            Assert.Equal(["/tmp/example.hor"], files);
            Assert.False(await PlatformDialogs.ConfirmAlert("Title", "Body"));
        }

        string[] exts = PlatformDialogFilters.ExtensionsOfFilters([new FileFilter("Source", "*.cs, *.hor")]);
        Assert.Equal(["cs", "hor"], exts);
    }

    [Fact]
    public void PlatformMenuItem_SymbolName_and_HelpSearch_match_enabled_visible_items()
    {
        int pickedCount = 0;
        var itemWithSymbol = new PlatformMenuItem
        {
            Label = "Open Workspace…",
            Shortcut = "Ctrl+O",
            SymbolName = "folder",
            Picked = () => pickedCount++
        };
        Assert.Equal("folder", itemWithSymbol.SymbolName);

        var disabledItem = new PlatformMenuItem
        {
            Label = "Open Disabled",
            Enabled = () => false,
            Picked = () => pickedCount++
        };

        var menus = new[]
        {
            new PlatformMenu("File", [
                itemWithSymbol,
                disabledItem,
                new PlatformMenuItem
                {
                    Label = "Recent",
                    Submenu = new PlatformMenu("Recent", () =>
                    [
                        new PlatformMenuItem { Label = "Open Recent Project", Picked = () => pickedCount++ }
                    ])
                }
            ]),
            new PlatformMenu("Hidden", [new PlatformMenuItem { Label = "Open Secret", Picked = () => { } }])
            {
                Visible = () => false
            }
        };

        IReadOnlyList<MacHelpSearchMatch> matches = MacMenuBarRules.SearchMenuItems(menus, "open", 10);
        Assert.Equal(2, matches.Count);
        Assert.Equal(["File", "Open Workspace…"], matches[0].Breadcrumb);
        Assert.Equal(["File", "Recent", "Open Recent Project"], matches[1].Breadcrumb);

        matches[0].Item.Picked?.Invoke();
        Assert.Equal(1, pickedCount);
    }

    [Fact]
    public void PlatformNotifications_defaults_to_safe_noop_and_forwards_ActionInvoked()
    {
        using (PlatformNotifications.UseForTesting(null))
        {
            Assert.False(PlatformNotifications.IsSupported);
            PlatformNotifications.Post(new PlatformNotificationRequest("n1", "Title", "Sub", "Body", TimeSensitive: true));
            PlatformNotifications.Clear("n1");
        }

        var fake = new FakeNotifications();
        PlatformNotificationAction? received = null;
        Action<PlatformNotificationAction> handler = action => received = action;
        PlatformNotifications.ActionInvoked += handler;
        try
        {
            using (PlatformNotifications.UseForTesting(fake))
            {
                Assert.True(PlatformNotifications.IsSupported);
                var req = new PlatformNotificationRequest("n2", "Build", "", "Done", PrimaryActionTitle: "Open");
                PlatformNotifications.Post(req);
                Assert.Equal(req, fake.LastPosted);

                PlatformNotifications.Clear("n2");
                Assert.Equal("n2", fake.LastCleared);

                fake.RaiseAction(new PlatformNotificationAction("n2", "primary"));
                Assert.Equal(new PlatformNotificationAction("n2", "primary"), received);
            }
        }
        finally
        {
            PlatformNotifications.ActionInvoked -= handler;
        }
    }

    [Fact]
    public async Task PlatformBiometrics_defaults_to_unavailable_false_and_supports_override()
    {
        using (PlatformBiometrics.UseForTesting(null))
        {
            Assert.False(PlatformBiometrics.IsAvailable);
            Assert.False(await PlatformBiometrics.AuthenticateAsync("Approve command"));
        }

        var fake = new FakeBiometrics(available: true, result: true);
        using (PlatformBiometrics.UseForTesting(fake))
        {
            Assert.True(PlatformBiometrics.IsAvailable);
            Assert.True(await PlatformBiometrics.AuthenticateAsync("Approve command"));
            Assert.Equal("Approve command", fake.LastReason);
        }
    }

    [Fact]
    public void PlatformMacServices_defaults_to_safe_noop_and_forwards_all_events()
    {
        using (PlatformMacServices.UseForTesting(null))
        {
            Assert.False(PlatformMacServices.IsSupported);
            PlatformMacServices.NoteRecentDocument("/tmp/a.txt");
            Assert.False(PlatformMacServices.BeginFileDrag("/tmp/a.txt"));
            PlatformMacServices.UpdateStatusItem("2", true, "Waiting", [("open", "Open")]);
            PlatformMacServices.ShowSharePicker(null, "hello", 10, 20);
            PlatformMacServices.OpenColorPanel(new Vector4(1, 0, 0, 1));
            Assert.Null(PlatformMacServices.BeginBackgroundActivity("indexing"));
        }

        var fake = new FakeMacServices();
        string? statusAction = null;
        Vector4? color = null;
        (string Kind, string Payload)? service = null;
        string? continuityPath = null;

        Action<string> onStatus = id => statusAction = id;
        Action<Vector4> onColor = c => color = c;
        Action<string, string> onService = (k, p) => service = (k, p);
        Action<string> onContinuity = p => continuityPath = p;

        PlatformMacServices.StatusItemAction += onStatus;
        PlatformMacServices.ColorPanelChanged += onColor;
        PlatformMacServices.ServiceInvoked += onService;
        PlatformMacServices.ContinuityImageReceived += onContinuity;

        try
        {
            using (PlatformMacServices.UseForTesting(fake))
            {
                Assert.True(PlatformMacServices.IsSupported);
                PlatformMacServices.NoteRecentDocument("/tmp/doc.md");
                Assert.True(PlatformMacServices.BeginFileDrag("/tmp/doc.md"));
                PlatformMacServices.UpdateStatusItem("3", false, "3 approvals", [("show", "Show")]);
                PlatformMacServices.ShowSharePicker("/tmp/doc.md", null, 100, 50);
                PlatformMacServices.OpenColorPanel(new Vector4(0.1f, 0.2f, 0.3f, 1.0f));
                using IDisposable? token = PlatformMacServices.BeginBackgroundActivity("build");
                Assert.NotNull(token);

                fake.RaiseAll();
                Assert.Equal("show", statusAction);
                Assert.Equal(new Vector4(0.25f, 0.5f, 0.75f, 1.0f), color);
                Assert.Equal(("askHexAgent", "explain this"), service);
                Assert.Equal("/tmp/scan.png", continuityPath);
            }
        }
        finally
        {
            PlatformMacServices.StatusItemAction -= onStatus;
            PlatformMacServices.ColorPanelChanged -= onColor;
            PlatformMacServices.ServiceInvoked -= onService;
            PlatformMacServices.ContinuityImageReceived -= onContinuity;
        }
    }

    [Fact]
    public void Mouse_tracks_ForceTouch_pressure_ForceClicked_edge_and_RotationDelta_resets_per_frame()
    {
        var input = new InputManager();

        // Stage 1 press: pressure updates, not force clicked
        input.Post(new InputEvent { Kind = InputEventKind.Pressure, PressureStage = 1, Pressure = 0.6f });
        input.Post(new InputEvent { Kind = InputEventKind.Rotate, RotationDelta = 12.5f });
        input.Post(new InputEvent { Kind = InputEventKind.Rotate, RotationDelta = -2.5f });
        input.UpdateState(0.016f);

        Assert.Equal(1, input.Mouse.PressureStage);
        Assert.Equal(0.6f, input.Mouse.Pressure, 4);
        Assert.False(input.Mouse.ForceClicked);
        Assert.Equal(10.0f, input.Mouse.RotationDelta, 4);

        // Next frame with no rotation resets RotationDelta, stage 1 -> 2 triggers ForceClicked edge
        input.Post(new InputEvent { Kind = InputEventKind.Pressure, PressureStage = 2, Pressure = 0.9f });
        input.UpdateState(0.016f);

        Assert.Equal(2, input.Mouse.PressureStage);
        Assert.Equal(0.9f, input.Mouse.Pressure, 4);
        Assert.True(input.Mouse.ForceClicked);
        Assert.Equal(0.0f, input.Mouse.RotationDelta, 4);

        // Holding stage 2 on subsequent frame must NOT re-trigger ForceClicked
        input.Post(new InputEvent { Kind = InputEventKind.Pressure, PressureStage = 2, Pressure = 0.85f });
        input.UpdateState(0.016f);

        Assert.Equal(2, input.Mouse.PressureStage);
        Assert.Equal(0.85f, input.Mouse.Pressure, 4);
        Assert.False(input.Mouse.ForceClicked);

        // Release to stage 0 clears pressure, then pressing back to stage 2 triggers ForceClicked again
        input.Post(new InputEvent { Kind = InputEventKind.Pressure, PressureStage = 0, Pressure = 0.0f });
        input.UpdateState(0.016f);
        Assert.Equal(0, input.Mouse.PressureStage);
        Assert.Equal(0.0f, input.Mouse.Pressure, 4);
        Assert.False(input.Mouse.ForceClicked);

        input.Post(new InputEvent { Kind = InputEventKind.Pressure, PressureStage = 2, Pressure = 1.0f });
        input.UpdateState(0.016f);
        Assert.True(input.Mouse.ForceClicked);

        // Withheld suppresses exposed properties cleanly
        input.Mouse.Withheld = true;
        Assert.Equal(0.0f, input.Mouse.Pressure);
        Assert.Equal(0, input.Mouse.PressureStage);
        Assert.False(input.Mouse.ForceClicked);
        Assert.Equal(0.0f, input.Mouse.RotationDelta);
        input.Mouse.Withheld = false;

        // Pointer cancel clears held pressure
        input.Post(new InputEvent { Kind = InputEventKind.PointerCancel, PointerKind = PointerKind.Mouse });
        input.UpdateState(0.016f);
        Assert.Equal(0, input.Mouse.PressureStage);
        Assert.Equal(0.0f, input.Mouse.Pressure);
    }

    [Fact]
    public void Mac_helper_formatters_and_non_mac_guards_are_safe()
    {
        if (OperatingSystem.IsMacOS())
        {
            Assert.Equal("H", MacStatusItem.FormatTitle("", busy: false));
            Assert.Equal("H ◌", MacStatusItem.FormatTitle("", busy: true));
            Assert.Equal("H ● 2", MacStatusItem.FormatTitle("2", busy: true));
            Assert.Equal(".png", MacServicesAndShare.ExtensionForContinuityType("public.png"));
            Assert.Equal(".pdf", MacServicesAndShare.ExtensionForContinuityType("com.adobe.pdf"));
            Assert.Equal(".tiff", MacServicesAndShare.ExtensionForContinuityType("public.tiff"));
            Assert.Null(MacServicesAndShare.ExtensionForContinuityType("public.plain-text"));
        }
        else
        {
            // On Windows/Linux, facades remain in safe no-op mode and never throw.
            Assert.False(PlatformNotifications.IsSupported);
            Assert.False(PlatformBiometrics.IsAvailable);
            Assert.False(PlatformMacServices.IsSupported);
        }
    }

    private sealed class FakeAppearance : IPlatformAppearance
    {
        public bool IsDark { get; set; }
        public (float R, float G, float B)? Accent { get; set; }
        public bool ReduceMotion { get; set; }
        public bool ReduceTransparency { get; set; }
        public bool IncreaseContrast { get; set; }
        public bool DifferentiateWithoutColor { get; set; }
        public event Action? Changed;
        public void RaiseChanged() => Changed?.Invoke();
    }

    private sealed class MinimalDialogs(string fileToReturn) : IPlatformDialogs
    {
        public Task<string?> OpenFile(string title, string directory, IReadOnlyList<(string Name, string Pattern)> filter, string picked = "") =>
            Task.FromResult<string?>(fileToReturn);

        public Task<string?> OpenFolder(string title, string directory) => Task.FromResult<string?>(null);

        public Task<string?> SaveFile(string title, string directory, string name, IReadOnlyList<(string Name, string Pattern)> filter) =>
            Task.FromResult<string?>(null);
    }

    private sealed class FakeNotifications : IPlatformNotifications
    {
        public bool IsSupported => true;
        public PlatformNotificationRequest? LastPosted { get; private set; }
        public string? LastCleared { get; private set; }
        public event Action<PlatformNotificationAction>? ActionInvoked;
        public void Post(PlatformNotificationRequest req) => LastPosted = req;
        public void Clear(string id) => LastCleared = id;
        public void RaiseAction(PlatformNotificationAction action) => ActionInvoked?.Invoke(action);
    }

    private sealed class FakeBiometrics(bool available, bool result) : IPlatformBiometrics
    {
        public bool IsAvailable => available;
        public string? LastReason { get; private set; }

        public Task<bool> AuthenticateAsync(string reason)
        {
            LastReason = reason;
            return Task.FromResult(result);
        }
    }

    private sealed class FakeMacServices : IPlatformMacServices
    {
        public bool IsSupported => true;
        public event Action<string>? StatusItemAction;
        public event Action<Vector4>? ColorPanelChanged;
        public event Action<string, string>? ServiceInvoked;
        public event Action<string>? ContinuityImageReceived;

        public void NoteRecentDocument(string path) { }
        public bool BeginFileDrag(string path) => !string.IsNullOrEmpty(path);
        public void UpdateStatusItem(string badge, bool busy, string statusLine, IReadOnlyList<(string Id, string Title)> menuActions) { }
        public void ShowSharePicker(string? filePath, string? text, float windowX, float windowY) { }
        public void OpenColorPanel(Vector4 initialRgba) { }
        public IDisposable? BeginBackgroundActivity(string reason) => new DummyToken();

        public void RaiseAll()
        {
            StatusItemAction?.Invoke("show");
            ColorPanelChanged?.Invoke(new Vector4(0.25f, 0.5f, 0.75f, 1.0f));
            ServiceInvoked?.Invoke("askHexAgent", "explain this");
            ContinuityImageReceived?.Invoke("/tmp/scan.png");
        }

        private sealed class DummyToken : IDisposable
        {
            public void Dispose() { }
        }
    }
}
