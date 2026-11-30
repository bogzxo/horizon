using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Core.Threading;
using Horizon.Logging;

namespace Horizon.Platform.Desktop;

internal readonly record struct Win32EfficiencyPolicy(bool Threads, bool Process)
{
    internal static Win32EfficiencyPolicy For(bool enabled, bool hidden, bool dormant, bool backgroundWorkActive) =>
        new(enabled && hidden, enabled && hidden && dormant && !backgroundWorkActive);
}

[SupportedOSPlatform("windows")]
internal sealed partial class Win32Efficiency : SimulationLoop.IPlatformThreading, IDisposable
{
    private const uint SetThreadInformationAccess = 0x0020;
    private const int ThreadPowerThrottling = 3, ProcessPowerThrottling = 4;
    private static readonly bool Enabled = !string.Equals(
        Environment.GetEnvironmentVariable("HORIZON_WIN_EFFICIENCY"), "off", StringComparison.OrdinalIgnoreCase);

    private readonly Lock gate = new();
    private readonly ThrottledThread render = new("render"), simulation = new("simulation");
    private IDisposable? registration;
    private Win32EfficiencyPolicy policy;
    private bool processEco, processFailed, disposed;

    internal void Install()
    {
        Win32Report.Set("efficiency.render", "normal");
        Win32Report.Set("efficiency.simulation", "normal");
        Win32Report.Set("efficiency.process", "normal");
        Win32Report.Set("wait.timer", SimulationLoop.WaitTimerMode);
        registration = SimulationLoop.RegisterPlatformThreading(this);
    }

    public void WaitTimerChanged(string mode) => Win32Report.Set("wait.timer", mode);

    public IDisposable? RegisterSimulationThread()
    {
        if (!Enabled)
            return null;
        lock (gate)
        {
            if (disposed)
                return null;
            simulation.Open();
            simulation.Set(policy.Threads);
            return new SimulationRegistration(this);
        }
    }

    public void UpdateRenderEfficiency(bool hidden, bool dormant, bool backgroundWorkActive)
    {
        if (!Enabled)
            return;
        lock (gate)
        {
            if (disposed)
                return;
            render.Open();
            Win32EfficiencyPolicy next = Win32EfficiencyPolicy.For(Enabled, hidden, dormant, backgroundWorkActive);
            if (next == policy)
                return;
            policy = next;
            render.Set(next.Threads);
            simulation.Set(next.Threads);
            SetProcess(next.Process);
        }
    }

    private void UnregisterSimulationThread()
    {
        lock (gate)
            simulation.Close();
    }

    public void Dispose()
    {
        registration?.Dispose();
        lock (gate)
        {
            disposed = true;
            SetProcess(false);
            render.Close();
            simulation.Close();
        }
    }

    private void SetProcess(bool eco)
    {
        if (processEco == eco || (eco && processFailed))
            return;

        var state = new ThrottlingState(eco);
        if (SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, in state, 12) == 0)
        {
            if (!processFailed)
                Log.Warning($"[Windows] Changing process EcoQoS failed ({Marshal.GetLastPInvokeError()}).");
            processFailed = true;
            return;
        }
        processEco = eco;
        Win32Report.Set("efficiency.process", eco ? "eco" : "normal");
    }

    private sealed class SimulationRegistration(Win32Efficiency owner) : IDisposable
    {
        public void Dispose() => owner.UnregisterSimulationThread();
    }

    private sealed class ThrottledThread(string name)
    {
        private readonly string reportKey = "efficiency." + name;
        private nint handle;
        private bool eco, failed;

        public void Open()
        {
            if (handle != 0 || failed)
                return;
            handle = OpenThread(SetThreadInformationAccess, 0, Win32.GetCurrentThreadId());
            if (handle == 0)
                Fail("capturing");
        }

        public void Set(bool next)
        {
            if (handle == 0 || eco == next || (next && failed))
                return;
            var state = new ThrottlingState(next);
            if (SetThreadInformation(handle, ThreadPowerThrottling, in state, 12) == 0)
            {
                Fail("changing EcoQoS for");
                return;
            }
            eco = next;
            Win32Report.Set(reportKey, eco ? "eco" : "normal");
        }

        public void Close()
        {
            if (handle == 0)
                return;
            Set(false);
            if (CloseHandle(handle) == 0)
                Fail("closing a handle for");
            handle = 0;
            eco = false;
        }

        private void Fail(string action)
        {
            if (!failed)
                Log.Warning($"[Windows] Failed while {action} the {name} thread ({Marshal.GetLastPInvokeError()}).");
            failed = true;
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private readonly struct ThrottlingState(bool eco)
    {
        private readonly uint version = 1;
        private readonly uint controlMask = eco ? 1u : 0u;
        private readonly uint stateMask = eco ? 1u : 0u;
    }

    [LibraryImport("kernel32.dll")]
    private static partial nint GetCurrentProcess();

    [LibraryImport("kernel32.dll", SetLastError = true)]
    private static partial nint OpenThread(uint access, int inheritHandle, uint threadId);

    [LibraryImport("kernel32.dll", SetLastError = true)]
    private static partial int SetThreadInformation(nint thread, int informationClass, in ThrottlingState information, uint size);

    [LibraryImport("kernel32.dll", SetLastError = true)]
    private static partial int SetProcessInformation(nint process, int informationClass, in ThrottlingState information, uint size);

    [LibraryImport("kernel32.dll", SetLastError = true)]
    private static partial int CloseHandle(nint handle);
}
