using Silk.NET.GLFW;
using Silk.NET.Input;

namespace Horizon.Platform.Desktop;

/// <summary>
/// The keyboard of <see cref="GlfwInputWithoutGamepads"/>, as Silk's GLFW one has it. A key is heard going down and
/// coming up, not held (a text box repeats keys itself), and the clipboard is GLFW's.
/// </summary>
internal sealed unsafe class GlfwKeyboard : IKeyboard
{
    private static readonly Silk.NET.Input.Key[] keys = [.. Enum.GetValues<Silk.NET.Input.Key>().Where(key => key != Silk.NET.Input.Key.Unknown)];

    private readonly Silk.NET.GLFW.Glfw glfw;
    private readonly WindowHandle* window;

    // The scancodes that are down, only ever touched on the thread of the window
    private readonly List<int> scancodesDown = [];

    public GlfwKeyboard(Silk.NET.GLFW.Glfw glfw, WindowHandle* window)
    {
        this.glfw = glfw;
        this.window = window;

        // GLFW has no pictures on its clipboard, Windows' own is asked for them
        if (OperatingSystem.IsWindows())
            Horizon.Input.ClipboardPicture.Reader ??= WindowsClipboard.Png;
    }

    public string Name => "Keyboard (GLFW)";

    public int Index => 0;

    public bool IsConnected => true;

    public IReadOnlyList<Silk.NET.Input.Key> SupportedKeys => keys;

    // Windows' clipboard asked for straight there (see WindowsClipboard), GLFW's everywhere else
    public string ClipboardText
    {
        get => OperatingSystem.IsWindows() ? WindowsClipboard.Text : glfw.GetClipboardString(window) ?? string.Empty;
        set
        {
            if (OperatingSystem.IsWindows())
                WindowsClipboard.Text = value;
            else
                glfw.SetClipboardString(window, value);
        }
    }

    public event Action<IKeyboard, Silk.NET.Input.Key, int>? KeyDown;
    public event Action<IKeyboard, Silk.NET.Input.Key, int>? KeyUp;
    public event Action<IKeyboard, char>? KeyChar;
    internal event Action<string>? TextEntered;

    internal bool UsesWholeText { get; } = OperatingSystem.IsWindows() && Win32Services.WindowsTextInputEnabled;

    public bool IsKeyPressed(Silk.NET.Input.Key key) => key != Silk.NET.Input.Key.Unknown && glfw.GetKey(window, ToGlfw(key)) == (int)InputAction.Press;

    public bool IsScancodePressed(int scancode) => scancodesDown.Contains(scancode);

    public void BeginInput() { }

    public void EndInput() { }

    /// <summary>
    /// Silk's keys are GLFW's by another name, the same numbers (a test holds them to it).
    /// </summary>
    internal static Silk.NET.Input.Key FromGlfw(Keys key) => (Silk.NET.Input.Key)(int)key;

    internal static Keys ToGlfw(Silk.NET.Input.Key key) => (Keys)(int)key;

    private bool Held(Keys left, Keys right) => glfw.GetKey(window, left) == (int)InputAction.Press || glfw.GetKey(window, right) == (int)InputAction.Press;

    internal void Hear(Keys key, int scancode, InputAction action)
    {
        switch (action)
        {
            case InputAction.Press:
                scancodesDown.Add(scancode);
                KeyDown?.Invoke(this, FromGlfw(key), scancode);
                break;
            case InputAction.Release:
                scancodesDown.Remove(scancode);
                KeyUp?.Invoke(this, FromGlfw(key), scancode);
                break;
        }
    }

    internal void HearChar(uint codepoint)
    {
        if (KeyChar is null && TextEntered is null) return;

        // Ctrl with a letter is a shortcut, never a letter. A real one comes as a control code GLFW drops already, a key
        // posted to the window (a script driving it) came through as the letter and Ctrl+A typed an a. Ctrl with Alt is
        // AltGr on Windows and types for real
        if (Held(Keys.ControlLeft, Keys.ControlRight) && !Held(Keys.AltLeft, Keys.AltRight))
            return;

        if (TextEntered is { } entered && ScalarText(codepoint) is { } text)
            entered(text);

        if (KeyChar is not { } keyChar)
            return;

        // Past the first plane (an emoji) it's two chars, which Silk's cuts down to one that means nothing
        if (codepoint > char.MaxValue && codepoint <= 0x10FFFF)
        {
            string pair = char.ConvertFromUtf32((int)codepoint);
            keyChar(this, pair[0]);
            keyChar(this, pair[1]);
        }
        else
        {
            keyChar(this, (char)codepoint);
        }
    }

    // GLFW calls back with a Unicode scalar. Keep it whole when passing it to the engine.
    internal static string? ScalarText(uint codepoint) => codepoint switch
    {
        >= 0xD800 and <= 0xDFFF or > 0x10FFFF => null,
        <= char.MaxValue => SilkInputSource.CharToString((char)codepoint),
        _ => char.ConvertFromUtf32((int)codepoint),
    };
}
