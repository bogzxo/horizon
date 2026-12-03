using System.Numerics;

using Horizon.Input;

namespace Horizon.Platform;

/// <summary>
/// The keys, the pointer and the text of a platform, as events in the order they happened (see <see cref="IInputSource"/>),
/// plus the few things that are asked of the devices themselves. The host owns the subscriptions and lets go of them
/// when it is disposed, whoever listens only listens.
/// </summary>
public interface IPlatformInput : IInputSource
{
    /// <summary>Where the pointer is right now in the pixels that are drawn into, for the mouse to start out there.</summary>
    Vector2 PointerPosition { get; }

    /// <summary>Locks the pointer to the window and hides it, raw where the system has that, or lets it go. Platform thread.</summary>
    void SetPointerCaptured(bool captured);

    /// <summary>
    /// What is on the clipboard as text, empty when nothing or something else. Platform thread only, the thread that
    /// raises <see cref="IPlatformEvents.EventsProcessed"/>, which is where the UI reads and writes it.
    /// </summary>
    string ClipboardText { get; set; }

    /// <summary>
    /// Opens the controllers plugged into the machine, null where none are read. Each one opened is a feed of its own,
    /// sampled by the host on its thread once it is started and until it is disposed.
    /// </summary>
    IPlatformGamepads? OpenGamepads();

    /// <summary>
    /// Puts the platform's soft keyboard (and its IME) up while something that takes text has a focus a finger gave
    /// it, or takes it down again. What it types comes back as text and key events like a real keyboard's.
    /// From any thread, done on the platform's.
    /// </summary>
    void SetTextInputActive(bool active) { }

    /// <summary>
    /// Tells the platform's IME where the text caret is (in window points) so its candidate window opens beside it.
    /// From any thread, done on the platform's.
    /// </summary>
    void SetTextInputRect(int x, int y, int width, int height) { }

    /// <summary>Publishes the focused control's text and geometry, or clears it for the given owner.</summary>
    void SetTextInputContext(object owner, TextInputContext? context)
    {
        if (context is { Caret: var rect })
            SetTextInputRect((int)MathF.Round(rect.X), (int)MathF.Round(rect.Y),
                Math.Max(1, (int)MathF.Round(rect.Width)), Math.Max(1, (int)MathF.Round(rect.Height)));
    }

    /// <summary>Shows the native definition of a word at a top-left-origin window point, where supported.</summary>
    bool ShowTextDefinition(string word, Vector2 point) => false;

    /// <summary>Reports the native text client's answers at the focused caret, where supported.</summary>
    void DescribeTextInput(Action<string> report) { }
}

/// <summary>
/// Controllers coming and going and what they hold, published as events. Nothing is heard until <see cref="Start"/>,
/// so whoever listens can have something claim the first slot before the first real one turns up (a script's pad).
/// </summary>
public interface IPlatformGamepads : IInputSource, IDisposable
{
    /// <summary>Starts listening, on the platform's thread once it gets there. From any thread.</summary>
    void Start();
}
