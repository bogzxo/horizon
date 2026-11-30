using System.Buffers;

namespace Horizon.UI.Components;

public partial class TerminalView
{
    private bool offscreenOutputChanged;

    /// <summary>Replaces an interactive shell with a task whose exit status comes directly from its process.</summary>
    public void StartTaskProcess(string command, string workingDirectory, IReadOnlyDictionary<string, string>? environment)
    {
        // A late exit from the replaced shell must not mark the new task as ended.
        if (process is not null)
            process.Exited -= Ended;
        sendWhenReady = null;
        Start(command, workingDirectory, environment);
    }

    // Called on the simulation thread, the same thread that normally drains terminal output in Update.
    internal bool SampleForegroundJob(bool offscreen)
    {
        if (offscreen || !IsShownInHierarchy)
        {
            offscreenOutputChanged |= DrainProcessOutput(1.0f);
            screen.SettleIfQuiet();
        }

        return EndedWith is null && Volatile.Read(ref exitedState) == 0 && screen.CommandRunning;
    }

    private bool DrainProcessOutput(float dt)
    {
        bool changed = false;
        while (TryDequeueArrived(out var chunk))
        {
            ReadOnlySpan<byte> span = chunk.Buffer.AsSpan(0, chunk.Length);
            // A frame the program asked to have shown whole (mode 2026) is held until its end or a tenth of a second,
            // then fed all at once, so a paint never shows half of it
            if (screen.SynchronizedOutput && heldFor < SYNC_MOST && span.IndexOf(SyncEnd) < 0)
            {
                held.Add(chunk);
                continue;
            }

            FeedHeld();
            screen.Feed(span);
            if (OnOutput is { } onOutput)
                onOutput(span.ToArray());
            ArrayPool<byte>.Shared.Return(chunk.Buffer);
            changed = true;
        }

        if (held.Count > 0)
        {
            heldFor += dt;
            if (heldFor >= SYNC_MOST || !screen.SynchronizedOutput)
            {
                FeedHeld();
                changed = true;
            }
        }
        return changed;
    }
}
