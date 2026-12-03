namespace Horizon.UI.Components;

public partial class TerminalPanel
{
    /// <summary>Samples every pane's shell integration state on the simulation thread.</summary>
    /// <param name="offscreen">Whether this panel's scene is not receiving UI updates.</param>
    public bool SampleForegroundJobs(bool offscreen)
    {
        bool running = false;
        foreach (TerminalTab tab in tabs)
            foreach (var leaf in tab.Leaves)
                if (leaf.Content is { } view)
                    running |= view.SampleForegroundJob(offscreen);
        return running;
    }
}
