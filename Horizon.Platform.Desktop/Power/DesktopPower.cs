using System.Runtime.CompilerServices;

using Horizon.Platform;

namespace Horizon.Platform.Desktop;

/// <summary>
/// Cross-platform desktop registration of <see cref="IPlatformPower"/>. Automatically registers the host OS power
/// provider with <see cref="PlatformPower"/> when <c>Horizon.Platform.Desktop</c> loads. On macOS this registers the
/// single <see cref="MacPower"/> instance once; on Linux it registers <see cref="LinuxPower"/>; on Windows the Win32
/// power package registers its own notification-based provider through <c>Win32Services</c>.
/// </summary>
public static class DesktopPower
{
    private static readonly Lock Gate = new();
    private static IPlatformPower? provider;

    [ModuleInitializer]
    internal static void Install() => EnsureInitialized();

    /// <summary>Ensures the OS-appropriate desktop power provider is registered with <see cref="PlatformPower"/>.</summary>
    public static void EnsureInitialized()
    {
        IPlatformPower? current;
        lock (Gate)
        {
            if (provider is null)
            {
                if (OperatingSystem.IsMacOS())
                {
                    var mac = new MacPower();
                    provider = mac;
                    PlatformPower.Register(mac);
                }
                else if (OperatingSystem.IsLinux())
                {
                    var linux = new LinuxPower();
                    provider = linux;
                    PlatformPower.Register(linux);
                }
            }

            current = provider;
        }

        if (OperatingSystem.IsMacOS() && current is MacPower macPower)
            macPower.EnsureSubscribed();
    }

    /// <summary>Disposes the active macOS power observer on host shutdown so a later host can re-register cleanly.</summary>
    internal static void DisposeMac()
    {
        if (!OperatingSystem.IsMacOS())
            return;

        MacPower? toDispose = null;
        lock (Gate)
        {
            if (provider is MacPower mac)
            {
                toDispose = mac;
                provider = null;
            }
        }

        toDispose?.Dispose();
    }

    private sealed class LinuxPower : IPlatformPower
    {
        private const long POLL_INTERVAL_MS = 15_000;
        private const string PowerSupplyRoot = "/sys/class/power_supply";
        private const string PlatformProfilePath = "/sys/firmware/acpi/platform_profile";

        private volatile bool isOnBattery;
        private volatile bool isLowPowerMode;
        private long nextPollMs;
        private int hasPolled;

        public event Action? Changed;

        public bool IsOnBattery
        {
            get
            {
                PollIfStale();
                return isOnBattery;
            }
        }

        public bool IsLowPowerMode
        {
            get
            {
                PollIfStale();
                return isLowPowerMode;
            }
        }

        private void PollIfStale()
        {
            long now = Environment.TickCount64;
            if (now < Volatile.Read(ref nextPollMs))
                return;

            Volatile.Write(ref nextPollMs, now + POLL_INTERVAL_MS);

            bool onBattery = ReadLinuxOnBattery();
            bool lowPower = ReadLinuxLowPower();
            bool wasPolled = Interlocked.Exchange(ref hasPolled, 1) != 0;
            bool changed = wasPolled && (onBattery != isOnBattery || lowPower != isLowPowerMode);

            isOnBattery = onBattery;
            isLowPowerMode = lowPower;

            if (changed)
                Changed?.Invoke();
        }

        private static bool ReadLinuxOnBattery()
        {
            try
            {
                if (!Directory.Exists(PowerSupplyRoot))
                    return false;

                bool sawMains = false;
                bool anyOnline = false;
                foreach (string entry in Directory.EnumerateDirectories(PowerSupplyRoot))
                {
                    string typePath = Path.Combine(entry, "type");
                    if (!File.Exists(typePath))
                        continue;

                    string type = File.ReadAllText(typePath).Trim();
                    if (!string.Equals(type, "Mains", StringComparison.OrdinalIgnoreCase))
                        continue;

                    sawMains = true;
                    string onlinePath = Path.Combine(entry, "online");
                    if (!File.Exists(onlinePath))
                        continue;

                    string online = File.ReadAllText(onlinePath).Trim();
                    if (online.Length > 0 && online[0] == '1')
                        anyOnline = true;
                }

                return sawMains && !anyOnline;
            }
            catch (Exception)
            {
                return false;
            }
        }

        private static bool ReadLinuxLowPower()
        {
            try
            {
                if (!File.Exists(PlatformProfilePath))
                    return false;

                string profile = File.ReadAllText(PlatformProfilePath);
                return profile.Contains("low-power", StringComparison.OrdinalIgnoreCase);
            }
            catch (Exception)
            {
                return false;
            }
        }
    }
}
