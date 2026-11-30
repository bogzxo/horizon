using System.Collections.Concurrent;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Logging;

namespace Horizon.Platform.Desktop;

internal enum Win32PowerSource { Ac, Battery, Ups }
internal enum Win32EnergySaver { Off, Standard, High }
internal enum Win32DisplayPower { Off, On, Dimmed }

internal readonly record struct Win32PowerState(Win32PowerSource Source, Win32EnergySaver Saver, Win32DisplayPower Display)
{
    internal static readonly Guid EnergySaverSetting = new("550e8400-e29b-41d4-a716-446655440000");
    internal static readonly Guid LegacySaverSetting = new("e00958c0-c213-4ace-ac77-fecced2eeea5");
    internal static readonly Guid SourceSetting = new("5d3e9a59-e9d5-4b00-a6bd-ff34ff516548");
    internal static readonly Guid DisplaySetting = new("6fe69556-704a-47a0-8f24-c28d936fda47");

    internal Win32PowerState Apply(Guid setting, uint value)
    {
        if (setting == EnergySaverSetting && value <= 2)
            return this with { Saver = (Win32EnergySaver)value };
        if (setting == LegacySaverSetting && value <= 1)
            return this with { Saver = (Win32EnergySaver)value };
        if (setting == SourceSetting && value <= 2)
            return this with { Source = (Win32PowerSource)value };
        if (setting == DisplaySetting && value <= 2)
            return this with { Display = (Win32DisplayPower)value };
        return this;
    }
}

[SupportedOSPlatform("windows")]
internal sealed unsafe partial class Win32Power : IPlatformPower, IDisposable
{
    private const uint DeviceNotifyCallback = 2, PowerSettingChange = 0x8013;
    private static readonly ConcurrentDictionary<nint, Win32Power> Subscriptions = new();
    private static int nextSubscription;

    private readonly Lock gate = new();
    private readonly nint subscription = Interlocked.Increment(ref nextSubscription);
    private readonly List<nint> registrations = [];
    private Win32PowerState state = new(Win32PowerSource.Ac, Win32EnergySaver.Off, Win32DisplayPower.On);
    private IPlatformPower? previous;
    private bool disposed;
    private int callbackFailed;

    public bool IsOnBattery => State.Source == Win32PowerSource.Battery;
    public bool IsLowPowerMode => State.Saver != Win32EnergySaver.Off;
    public event Action? Changed;
    internal event Action? DisplayChanged;

    internal Win32PowerState State
    {
        get { lock (gate) return state; }
    }

    internal void Install()
    {
        // Seed startup state before the asynchronous power-setting notifications arrive.
        if (GetSystemPowerStatus(out SystemPowerStatus power) != 0)
        {
            state = state with
            {
                Source = power.Ac == 0 ? Win32PowerSource.Battery : Win32PowerSource.Ac,
                Saver = power.EnergySaver == 1 ? Win32EnergySaver.Standard : Win32EnergySaver.Off
            };
        }
        previous = PlatformPower.Current;
        PlatformPower.Register(this);
        Report(state);
        Subscriptions[subscription] = this;

        bool saver = Win32Version.Build >= 26100 && Register(Win32PowerState.EnergySaverSetting, "Energy Saver");
        saver = saver || Register(Win32PowerState.LegacySaverSetting, "Battery Saver");
        bool source = Register(Win32PowerState.SourceSetting, "power source");
        bool display = Register(Win32PowerState.DisplaySetting, "console display");
        Win32Report.Set("power.notifications", saver && source && display ? "registered" :
            registrations.Count > 0 ? "partial" : "unavailable");
    }

    private bool Register(Guid setting, string name)
    {
        var recipient = new CallbackSubscription { Callback = &OnNotification, Context = subscription };
        uint error = PowerSettingRegisterNotification(in setting, DeviceNotifyCallback, &recipient, out nint handle);
        if (error == 0 && handle != 0)
        {
            registrations.Add(handle);
            return true;
        }

        Log.Warning($"[Windows] {name} notifications are unavailable ({error}).");
        return false;
    }

    internal void Apply(Guid setting, uint value)
    {
        Win32PowerState before, after;
        lock (gate)
        {
            if (disposed)
                return;
            before = state;
            after = state = before.Apply(setting, value);
            if (before == after)
                return;
            Report(after);
        }

        if (before.Source != after.Source || before.Saver != after.Saver)
            Changed?.Invoke();
        if (before.Display != after.Display)
            DisplayChanged?.Invoke();
    }

    private static void Report(Win32PowerState value)
    {
        if (!Win32Report.Enabled)
            return;

        Win32Report.Set("power.source", value.Source switch
        {
            Win32PowerSource.Battery => "battery",
            Win32PowerSource.Ups => "ups",
            _ => "ac"
        });
        Win32Report.Set("power.energy_saver", value.Saver switch
        {
            Win32EnergySaver.Standard => "standard",
            Win32EnergySaver.High => "high",
            _ => "off"
        });
        Win32Report.Set("power.display", value.Display switch
        {
            Win32DisplayPower.Off => "off",
            Win32DisplayPower.Dimmed => "dimmed",
            _ => "on"
        });
    }

    public void Dispose()
    {
        lock (gate)
        {
            if (disposed)
                return;
            disposed = true;
        }

        Subscriptions.TryRemove(subscription, out _);
        foreach (nint registration in registrations)
        {
            uint error = PowerSettingUnregisterNotification(registration);
            if (error != 0)
                Log.Warning($"[Windows] Unregistering a power setting notification failed ({error}).");
        }
        registrations.Clear();
        if (previous is not null && ReferenceEquals(PlatformPower.Current, this))
            PlatformPower.Register(previous);
    }

    [StructLayout(LayoutKind.Sequential)]
    private readonly record struct SystemPowerStatus(byte Ac, byte Battery, byte Percent, byte EnergySaver,
        uint BatteryLifeSeconds, uint FullBatteryLifeSeconds);

    [LibraryImport("kernel32.dll")]
    private static partial int GetSystemPowerStatus(out SystemPowerStatus status);

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static uint OnNotification(nint context, uint type, PowerBroadcastSetting* setting)
    {
        if (type != PowerSettingChange || setting == null || setting->DataLength != sizeof(uint) ||
            !Subscriptions.TryGetValue(context, out Win32Power? power))
            return 0;

        try
        {
            power.Apply(setting->Setting, setting->Value);
        }
        catch (Exception e)
        {
            if (Interlocked.Exchange(ref power.callbackFailed, 1) == 0)
                Log.Warning($"[Windows] A power notification handler failed: {e.Message}");
        }
        return 0;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct PowerBroadcastSetting
    {
        public Guid Setting;
        public uint DataLength;
        public uint Value;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct CallbackSubscription
    {
        public delegate* unmanaged[Stdcall]<nint, uint, PowerBroadcastSetting*, uint> Callback;
        public nint Context;
    }

    [LibraryImport("powrprof.dll")]
    private static partial uint PowerSettingRegisterNotification(in Guid setting, uint flags, CallbackSubscription* recipient, out nint registration);

    [LibraryImport("powrprof.dll")]
    private static partial uint PowerSettingUnregisterNotification(nint registration);
}
