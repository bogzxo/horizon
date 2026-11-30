using System.Numerics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Input;
using Horizon.Platform;
using Horizon.Platform.Desktop;

namespace Horizon.Tests.Platform;

/// <summary>
/// The Win32 base the Windows integrations share (package W0 of hex/docs/windows-native-plan.md): the COM object base
/// walked through its table as a caller would, HSTRINGs and Windows Runtime activation, IAsyncInfo polling, window
/// subclasses, the raise path through WindowsTouch, the platform report and the shared platform types' defaults.
/// Anything native runs on Windows only and passes elsewhere.
/// </summary>
[Collection("UI focus restoration")]
public sealed unsafe class Win32BaseTests
{
    // ---- Shared platform types

    [Fact]
    public void Attention_progress_and_launch_items_default_to_doing_nothing()
    {
        IPlatformAttention attention = new BareAttention();
        attention.SetProgress(AttentionProgress.Normal, 0.5);
        attention.SetProgress(AttentionProgress.Indeterminate);
        attention.SetLaunchItems([new PlatformLaunchItem("Open folder", "--folder C:\\work", "Recent")]);
        attention.SetLaunchItems(null);

        var item = new PlatformLaunchItem("New window", "--new-window");
        Assert.Equal("", item.Group);
        Assert.Null(item.IconPath);
        Assert.Equal(new PlatformLaunchItem("New window", "--new-window"), item);
        Assert.Equal(5, Enum.GetValues<AttentionProgress>().Length);
    }

    [Fact]
    public void Appearance_is_supported_only_with_a_provider_registered()
    {
        using (PlatformAppearance.UseForTesting(null))
            Assert.False(PlatformAppearance.IsSupported);

        using (PlatformAppearance.UseForTesting(new DarkAppearance()))
        {
            Assert.True(PlatformAppearance.IsSupported);
            Assert.True(PlatformAppearance.IsDark);
        }
    }

    [Fact]
    public void Activity_holds_nothing_by_default_and_goes_to_the_registered_provider()
    {
        using (PlatformActivity.UseForTesting(null))
        {
            Assert.False(PlatformActivity.IsSupported);
            using IDisposable nothing = PlatformActivity.Hold("a build");
            Assert.NotNull(nothing);
        }

        var counting = new CountingActivity();
        using (PlatformActivity.UseForTesting(counting))
        {
            Assert.True(PlatformActivity.IsSupported);
            IDisposable first = PlatformActivity.Hold("an agent");
            IDisposable second = PlatformActivity.Hold("a task");
            Assert.Equal(2, counting.Held);
            Assert.Equal(["an agent", "a task"], counting.Reasons);
            first.Dispose();
            first.Dispose();
            Assert.Equal(1, counting.Held);
            second.Dispose();
            Assert.Equal(0, counting.Held);
        }

        using (PlatformActivity.UseForTesting(new ThrowingActivity()))
        {
            using IDisposable refused = PlatformActivity.Hold("anything");
            Assert.NotNull(refused);
        }

        Assert.False(PlatformActivity.IsSupported);
    }

    [Fact]
    public void Frame_appearance_is_a_value()
    {
        var dark = new PlatformFrameAppearance(true, (0.1f, 0.2f, 0.3f));
        Assert.Equal(new PlatformFrameAppearance(true, (0.1f, 0.2f, 0.3f)), dark);
        Assert.NotEqual(dark with { Border = null }, dark);
        Assert.Null(new PlatformFrameAppearance(false, null).Border);
    }

    // ---- The platform report

    [Fact]
    public void Report_writes_sorted_lines_and_only_when_a_value_changes()
    {
        string folder = Directory.CreateTempSubdirectory("horizon-report-").FullName;
        string file = Path.Combine(folder, "nested", "report.txt");
        try
        {
            using (Win32Report.UseForTesting(file))
            {
                Assert.True(Win32Report.Enabled);
                Win32Report.Set("window.hwnd", "0x1234");
                Win32Report.Set("os.build", 26300L);
                Win32Report.Set("window.custom_frame", true);
                Win32Report.Set("display.refresh_hz", 59.94);
                Assert.Equal(4, Win32Report.Writes);
                Assert.Equal("display.refresh_hz=59.940\nos.build=26300\nwindow.custom_frame=1\nwindow.hwnd=0x1234\n", File.ReadAllText(file));

                // The same value again is no write
                Win32Report.Set("os.build", 26300L);
                Assert.Equal(4, Win32Report.Writes);

                // Counting, a line break in a value and an '=' in a key can't break the format
                Win32Report.Increment("chrome.system_menu_shown");
                Win32Report.Increment("chrome.system_menu_shown");
                Win32Report.Set("bad=key", "two\nlines");
                Assert.Equal("2", Win32Report.Get("chrome.system_menu_shown"));
                Assert.Equal("two lines", Win32Report.Get("bad_key"));

                Win32Report.Remove("window.hwnd");
                string[] lines = File.ReadAllLines(file);
                Assert.Equal(["bad_key=two lines", "chrome.system_menu_shown=2", "display.refresh_hz=59.940", "os.build=26300", "window.custom_frame=1"], lines);
                Assert.False(File.Exists(file + ".tmp"));
            }

            using (Win32Report.UseForTesting(null))
            {
                Assert.False(Win32Report.Enabled);
                Win32Report.Set("os.build", 1L);
                Assert.Null(Win32Report.Get("os.build"));
                Assert.Equal(0, Win32Report.Writes);
            }
        }
        finally
        {
            Directory.Delete(folder, recursive: true);
        }
    }

    [Fact]
    public void Report_recovers_after_a_reader_blocks_replacing_the_file()
    {
        if (!OperatingSystem.IsWindows())
            return;

        string folder = Directory.CreateTempSubdirectory("horizon-report-reader-").FullName;
        string file = Path.Combine(folder, "report.txt");
        try
        {
            using var scope = Win32Report.UseForTesting(file);
            Win32Report.Set("test.state", "before");
            using (var reader = new FileStream(file, FileMode.Open, FileAccess.Read, FileShare.Read))
            {
                Win32Report.Set("test.state", "after");
                Assert.True(Win32Report.Enabled);
                Assert.Equal(1, Win32Report.Writes);
                Assert.Equal("test.state=before\n", File.ReadAllText(file));
            }

            Win32Report.Set("test.state", "after");
            Assert.Equal(2, Win32Report.Writes);
            Assert.Equal("test.state=after\n", File.ReadAllText(file));
            Assert.False(File.Exists(file + ".tmp"));
        }
        finally
        {
            Directory.Delete(folder, recursive: true);
        }
    }

    [Fact]
    public void Report_format_is_one_line_per_key()
    {
        Assert.Equal("", Win32Report.Format([]));
        Assert.Equal("a=1\nb=\n", Win32Report.Format([new("a", "1"), new("b", "")]));
    }

    // ---- Windows: the version

    [Fact]
    public void Version_is_the_real_build()
    {
        if (!OperatingSystem.IsWindows())
        {
            Assert.Equal(0, Win32Version.Build);
            return;
        }

        Assert.Equal(Environment.OSVersion.Version.Build, Win32Version.Build);
        Assert.Equal(10, Win32Version.Major);
        Assert.True(Win32Version.IsAtLeast(17763));
        Assert.False(Win32Version.IsAtLeast(int.MaxValue));
    }

    // ---- Windows: the COM object base

    [Fact]
    public void Com_object_answers_a_caller_walking_its_table_and_frees_itself_at_zero()
    {
        if (!OperatingSystem.IsWindows())
            return;

        var adder = new Adder();
        nint self = adder.Pointer;
        Assert.NotEqual(0, self);
        Assert.Equal(1, adder.References);

        // IUnknown through slot 0, the same pointer and one reference more
        Assert.Equal(0, Win32Com.QueryInterface(self, Win32Com.IID_IUnknown, out nint unknown));
        Assert.Equal(self, unknown);
        Assert.Equal(2, adder.References);

        // Its own interface, and one it hasn't
        Assert.Equal(0, Win32Com.QueryInterface(self, Adder.IID, out nint own));
        Assert.Equal(self, own);
        Assert.Equal(unchecked((int)0x80004002), Win32Com.QueryInterface(self, Guid.NewGuid(), out nint none));
        Assert.Equal(0, none);
        Assert.Equal(3, adder.References);

        // Its method in slot 3, called the way the system would
        int sum = 0;
        var add = (delegate* unmanaged[Stdcall]<nint, int, int, int*, int>)Win32Com.Method(self, 3);
        Assert.Equal(0, add(self, 2, 40, &sum));
        Assert.Equal(42, sum);
        Assert.Equal(1, adder.Calls);

        // AddRef and Release by slot, and the maker's reference last
        Assert.Equal(4u, Win32Com.AddRef(self));
        Assert.Equal(3u, Win32Com.Release(self));
        Assert.Equal(2u, Win32Com.Release(self));
        Assert.Equal(1u, Win32Com.Release(self));
        Assert.False(adder.IsReleased);
        adder.Dispose();
        adder.Dispose();
        Assert.True(adder.IsReleased);
        Assert.Equal(0, adder.Pointer);
        Assert.Equal(0, adder.References);
        Assert.Equal(1, adder.ReleasedCount);
    }

    [Fact]
    public void Com_object_outlives_its_maker_while_the_system_holds_it()
    {
        if (!OperatingSystem.IsWindows())
            return;

        var adder = new Adder();
        nint self = adder.Pointer;
        Win32Com.AddRef(self);
        adder.Dispose();
        Assert.False(adder.IsReleased);

        GC.Collect();
        GC.WaitForPendingFinalizers();
        int sum = 0;
        var add = (delegate* unmanaged[Stdcall]<nint, int, int, int*, int>)Win32Com.Method(self, 3);
        Assert.Equal(0, add(self, 1, 1, &sum));
        Assert.Equal(2, sum);

        Assert.Equal(0u, Win32Com.Release(self));
        Assert.True(adder.IsReleased);
    }

    [Fact]
    public void Inspectable_com_object_says_its_class_and_trust()
    {
        if (!OperatingSystem.IsWindows())
            return;

        using var info = new FakeAsyncInfo(Win32WinRT.AsyncStatus.Started);
        nint self = info.Pointer;
        Assert.Equal(0, Win32Com.QueryInterface(self, Win32Com.IID_IInspectable, out nint inspectable));
        using (new Win32ComRef(inspectable))
        {
            Assert.Equal("Horizon.Tests.FakeAsyncInfo", Win32WinRT.GetRuntimeClassName(inspectable));

            int trust = -1;
            Assert.Equal(0, Win32Com.Call(inspectable, 5, (nint)(&trust)));
            Assert.Equal(0, trust);

            uint count = 9;
            Guid* iids = (Guid*)1;
            var getIids = (delegate* unmanaged[Stdcall]<nint, uint*, Guid**, int>)Win32Com.Method(inspectable, 3);
            Assert.Equal(0, getIids(inspectable, &count, &iids));
            Assert.Equal(0u, count);
            Assert.True(iids == null);
        }

        Assert.Equal(0, Win32Com.QueryInterface(self, Win32Com.IID_IAgileObject, out nint agile));
        Win32Com.Release(agile);
        Assert.Equal(1, info.References);
    }

    // ---- Windows: the Windows Runtime

    [Fact]
    public void Hstrings_round_trip()
    {
        if (!OperatingSystem.IsWindows())
            return;

        foreach (string text in new[] { "hello", "Windows.Foundation.Uri", "caf\u00E9 \U0001F600", "nul\0inside", new string('x', 5000) })
        {
            Assert.Equal(0, Win32WinRT.CreateString(text, out nint made));
            Assert.NotEqual(0, made);
            Assert.Equal(text, Win32WinRT.ReadString(made));
            Win32WinRT.DeleteString(made);
        }

        // An empty string is the null HSTRING, which reads as empty
        Assert.Equal(0, Win32WinRT.CreateString("", out nint empty));
        Assert.Equal(0, empty);
        Assert.Equal("", Win32WinRT.ReadString(0));
        Win32WinRT.DeleteString(0);

        using Win32HString held = Win32HString.Create("held");
        Assert.Equal("held", Win32WinRT.ReadString(held.Handle));
    }

    [Fact]
    public void Runtime_classes_activate_by_name()
    {
        if (!OperatingSystem.IsWindows())
            return;

        Assert.True(Win32WinRT.EnsureInitialized());

        const string xml = "Windows.Data.Xml.Dom.XmlDocument";
        Assert.Equal(0, Win32WinRT.ActivateInstance(xml, out nint document));
        using (new Win32ComRef(document))
            Assert.Equal(xml, Win32WinRT.GetRuntimeClassName(document));

        Assert.Equal(0, Win32WinRT.GetActivationFactory(xml, Win32WinRT.IID_IActivationFactory, out nint factory));
        Assert.NotEqual(0, factory);
        Win32Com.Release(ref factory);
        Assert.Equal(0, factory);

        Assert.True(Win32WinRT.ActivateInstance("Horizon.No.Such.Class", out nint missing) < 0);
        Assert.Equal(0, missing);
    }

    [Fact]
    public void Async_info_is_polled_to_its_end()
    {
        if (!OperatingSystem.IsWindows())
            return;

        using var operation = new FakeAsyncInfo(Win32WinRT.AsyncStatus.Started);
        Assert.Equal(Win32WinRT.AsyncStatus.Started, Win32WinRT.Poll(operation.Pointer, out int error));
        Assert.Equal(0, error);

        // Times out while started, then finishes on the second look
        Assert.Equal(Win32WinRT.AsyncStatus.Started, Win32WinRT.Wait(operation.Pointer, TimeSpan.FromMilliseconds(20), out _));
        operation.CompleteAfterPolls(2);
        Assert.Equal(Win32WinRT.AsyncStatus.Completed, Win32WinRT.Wait(operation.Pointer, TimeSpan.FromSeconds(5), out error));
        Assert.Equal(0, error);

        operation.Fail(unchecked((int)0x80070005));
        Assert.Equal(Win32WinRT.AsyncStatus.Error, Win32WinRT.Poll(operation.Pointer, out error));
        Assert.Equal(unchecked((int)0x80070005), error);

        Assert.Equal(0, Win32WinRT.Cancel(operation.Pointer));
        Assert.True(operation.Cancelled);

        // Something that isn't an operation can't be polled, and says so
        using var adder = new Adder();
        Assert.Equal(Win32WinRT.AsyncStatus.Error, Win32WinRT.Poll(adder.Pointer, out error));
        Assert.Equal(unchecked((int)0x80004002), error);
        Assert.Equal(1, operation.References);
    }

    // ---- Windows: subclasses and the raise path

    [Fact]
    public void Subclass_hears_messages_answers_them_and_comes_off()
    {
        if (!OperatingSystem.IsWindows())
            return;

        nint window = MessageWindow();
        try
        {
            const uint asked = 0x8000 + 0x42;
            var heard = new List<uint>();
            Win32Subclass? subclass = Win32Subclass.Install(window, Win32Subclass.Ids.Chrome, "test", (nint hwnd, uint message, nint wParam, nint lParam, out nint result) =>
            {
                heard.Add(message);
                result = message == asked ? wParam + 1 : 0;
                return message == asked;
            });

            Assert.NotNull(subclass);
            Assert.True(subclass.Installed);
            Assert.Equal(42, Win32.SendMessageW(window, asked, 41, 0));
            Assert.Contains(asked, heard);

            // A handler that throws is left out from then on, the window carries on
            Win32Subclass? throwing = Win32Subclass.Install(window, Win32Subclass.Ids.Shell, "throwing", (nint hwnd, uint message, nint wParam, nint lParam, out nint result) =>
                throw new InvalidOperationException("on purpose"));
            Assert.NotNull(throwing);
            Assert.Equal(42, Win32.SendMessageW(window, asked, 41, 0));
            Assert.Equal(42, Win32.SendMessageW(window, asked, 41, 0));
            throwing.Dispose();

            subclass.Dispose();
            subclass.Dispose();
            Assert.False(subclass.Installed);
            heard.Clear();
            Assert.Equal(0, Win32.SendMessageW(window, asked, 41, 0));
            Assert.Empty(heard);
        }
        finally
        {
            Win32.DestroyWindow(window);
        }
    }

    [Fact]
    public void Subclass_comes_off_with_its_window()
    {
        if (!OperatingSystem.IsWindows())
            return;

        nint window = MessageWindow();
        Win32Subclass? subclass = Win32Subclass.Install(window, Win32Subclass.Ids.System, "test", (nint hwnd, uint message, nint wParam, nint lParam, out nint result) =>
        {
            result = 0;
            return false;
        });
        Assert.NotNull(subclass);
        Assert.True(Win32.DestroyWindow(window));
        Assert.False(subclass.Installed);
        subclass.Dispose();

        Assert.Null(Win32Subclass.Install(0, Win32Subclass.Ids.System, "none", (nint hwnd, uint message, nint wParam, nint lParam, out nint result) =>
        {
            result = 0;
            return false;
        }));
    }

    [Fact]
    public void Input_raised_through_the_touch_source_reaches_its_listeners()
    {
        if (!OperatingSystem.IsWindows())
            return;

        nint window = MessageWindow();
        try
        {
            var touch = new WindowsTouch(window, at => at);
            var heard = new List<InputEvent>();
            InputEvent scroll = new() { Kind = InputEventKind.Scroll, ScrollY = 1.0f, Position = new Vector2(3, 4) };

            // Nobody listens yet
            Assert.False(WindowsTouch.TryRaise(window, scroll));

            touch.EventReceived += heard.Add;
            Assert.True(WindowsTouch.TryRaise(window, scroll));
            Assert.Equal(scroll, Assert.Single(heard));
            Assert.False(WindowsTouch.TryRaise(window + 1, scroll));

            touch.Dispose();
            Assert.False(WindowsTouch.TryRaise(window, scroll));
            Assert.Single(heard);

            // With no window installed there's nowhere to raise to
            Assert.Null(Win32Services.Current);
            Assert.False(Win32Services.RaiseInput(scroll));
        }
        finally
        {
            Win32.DestroyWindow(window);
        }
    }

    [Fact]
    public void Dpi_awareness_names_the_contexts()
    {
        if (!OperatingSystem.IsWindows())
            return;

        Assert.Equal("per_monitor_v2", Win32Services.AwarenessName(-4));
        Assert.Equal("per_monitor", Win32Services.AwarenessName(-3));
        Assert.Equal("system", Win32Services.AwarenessName(-2));
        Assert.Equal("unaware", Win32Services.AwarenessName(-1));
        Assert.Equal("unknown", Win32Services.AwarenessName(0));
    }

    [SupportedOSPlatform("windows")]
    private static nint MessageWindow()
    {
        nint window = Win32.CreateWindowExW(0, "STATIC", null, 0, 0, 0, 0, 0, Win32.HWND_MESSAGE, 0, 0, 0);
        Assert.NotEqual(0, window);
        return window;
    }

    // ---- Fakes

    private sealed class BareAttention : IPlatformAttention
    {
        public void RequestAttention(bool critical) { }
        public void SetBadge(string? label) { }
    }

    private sealed class DarkAppearance : IPlatformAppearance
    {
        public bool IsDark => true;
        public (float R, float G, float B)? Accent => null;
        public event Action Changed { add { } remove { } }
    }

    private sealed class CountingActivity : IPlatformActivity
    {
        public int Held;
        public List<string> Reasons { get; } = [];

        public IDisposable Hold(string reason)
        {
            Reasons.Add(reason);
            Held++;
            return new Release(this);
        }

        private sealed class Release(CountingActivity owner) : IDisposable
        {
            private bool done;

            public void Dispose()
            {
                if (done) return;
                done = true;
                owner.Held--;
            }
        }
    }

    private sealed class ThrowingActivity : IPlatformActivity
    {
        public IDisposable Hold(string reason) => throw new InvalidOperationException("no power requests here");
    }

    // A COM object of one method in slot 3: HRESULT Add(int a, int b, int* sum)
    [SupportedOSPlatform("windows")]
    private sealed class Adder() : Win32ComObject(Table)
    {
        public static readonly Guid IID = new("6C3D3A57-1E0B-4F0D-9C1B-0A9C6D5E4F31");
        private static readonly nint* Table = MakeTable();

        public int Calls;
        public int ReleasedCount;

        protected override bool Supports(in Guid iid) => iid == IID;

        protected override void OnReleased() => ReleasedCount++;

        private static nint* MakeTable()
        {
            nint* table = CreateVtable(4, inspectable: false);
            table[3] = (nint)(delegate* unmanaged[Stdcall]<nint, int, int, int*, int>)&Add;
            return table;
        }

        [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
        private static int Add(nint self, int a, int b, int* sum)
        {
            Adder? adder = From<Adder>(self);
            if (adder is null || sum == null)
                return unchecked((int)0x80004003);

            adder.Calls++;
            *sum = a + b;
            return 0;
        }
    }

    // IAsyncInfo, written here: get_Id 6, get_Status 7, get_ErrorCode 8, Cancel 9, Close 10
    [SupportedOSPlatform("windows")]
    private sealed class FakeAsyncInfo(Win32WinRT.AsyncStatus status) : Win32ComObject(Table)
    {
        private static readonly nint* Table = MakeTable();

        private Win32WinRT.AsyncStatus status = status;
        private int errorCode, pollsLeft = -1;

        public bool Cancelled { get; private set; }

        protected override bool Inspectable => true;
        protected override string RuntimeClassName => "Horizon.Tests.FakeAsyncInfo";
        protected override bool Supports(in Guid iid) => iid == Win32WinRT.IID_IAsyncInfo;

        public void CompleteAfterPolls(int polls) => pollsLeft = polls;

        public void Fail(int hr)
        {
            status = Win32WinRT.AsyncStatus.Error;
            errorCode = hr;
        }

        private static nint* MakeTable()
        {
            nint* table = CreateVtable(11, inspectable: true);
            table[6] = (nint)(delegate* unmanaged[Stdcall]<nint, uint*, int>)&GetId;
            table[7] = (nint)(delegate* unmanaged[Stdcall]<nint, int*, int>)&GetStatus;
            table[8] = (nint)(delegate* unmanaged[Stdcall]<nint, int*, int>)&GetErrorCode;
            table[9] = (nint)(delegate* unmanaged[Stdcall]<nint, int>)&Cancel;
            table[10] = (nint)(delegate* unmanaged[Stdcall]<nint, int>)&Close;
            return table;
        }

        [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
        private static int GetId(nint self, uint* id)
        {
            *id = 7;
            return 0;
        }

        [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
        private static int GetStatus(nint self, int* value)
        {
            FakeAsyncInfo info = From<FakeAsyncInfo>(self)!;
            if (info.pollsLeft > 0 && --info.pollsLeft == 0)
                info.status = Win32WinRT.AsyncStatus.Completed;
            *value = (int)info.status;
            return 0;
        }

        [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
        private static int GetErrorCode(nint self, int* value)
        {
            *value = From<FakeAsyncInfo>(self)!.errorCode;
            return 0;
        }

        [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
        private static int Cancel(nint self)
        {
            From<FakeAsyncInfo>(self)!.Cancelled = true;
            return 0;
        }

        [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
        private static int Close(nint self) => 0;
    }
}
