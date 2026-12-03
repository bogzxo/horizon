using System.Diagnostics;
using System.Numerics;
using Silk.NET.Input;

using Horizon.Input;
using Key = Horizon.Input.Key;
using MouseButton = Horizon.Input.MouseButton;
using Keyboard = Horizon.Input.Keyboard;

namespace Horizon.Platform.Desktop;

/// <summary>The desktop keyboard and mouse translated at the platform boundary.</summary>
internal sealed class SilkInputSource : IInputSource, IDisposable
{
    internal static readonly string[] AsciiStrings = CreateAsciiStrings();

    private static string[] CreateAsciiStrings()
    {
        var table = new string[128];
        for (int i = 0; i < table.Length; i++)
            table[i] = ((char)i).ToString();
        return table;
    }

    internal static string CharToString(char character) => character < 128 ? AsciiStrings[character] : character.ToString();

    private readonly IKeyboard[] keyboards;
    private readonly IMouse[] mice;
    private readonly Func<Vector2, Vector2> toPixels;
    private readonly Action<InputEvent>? sdlTextHandler;
    public event Action<InputEvent>? EventReceived;

    public SilkInputSource(IInputContext context, Func<Vector2, Vector2> toPixels)
    {
        this.toPixels = toPixels;
        if (DesktopWindow.UsesSdl)
        {
            MacScrollWatch.Install();
            sdlTextHandler = Raise;
            SdlTextEditing.Install(sdlTextHandler);
        }
        keyboards = [.. context.Keyboards];
        mice = [.. context.Mice];
        foreach (var keyboard in keyboards)
        {
            keyboard.KeyDown += OnKeyDown;
            keyboard.KeyUp += OnKeyUp;
            if (keyboard is GlfwKeyboard { UsesWholeText: true } glfw)
                glfw.TextEntered += OnTextEntered;
            else
                keyboard.KeyChar += OnCharacter;
        }
        foreach (var mouse in mice)
        {
            mouse.MouseMove += OnMove;
            mouse.MouseDown += OnMouseDown;
            mouse.MouseUp += OnMouseUp;
            mouse.Scroll += OnScroll;
        }
    }

    /// <summary>Says an event of the platform's own (a gesture) as if it came from a device.</summary>
    internal Action<ScrollPhase>? ScrollHeard { get; set; }

    internal void Raise(InputEvent input)
    {
        EventReceived?.Invoke(input);
        if (input.Kind == InputEventKind.Scroll)
            ScrollHeard?.Invoke(input.ScrollPhase);
    }

    private void OnKeyDown(IKeyboard device, Silk.NET.Input.Key key, int code)
    {
        if (OperatingSystem.IsMacOS() && DesktopWindow.UsesSdl && SdlTextEditing.ConsumedKeyDown(code))
            return;

        var input = InputEvent.KeyChange((Key)key, true) with { Modifiers = ModifiersOf(device), HasModifierSnapshot = true };
        if ((Key)key == Key.V && PrimaryHeld(device))
        {
            // Clipboard access belongs to the window thread, and its text belongs to this exact key event.
            string text;
            try { text = device.ClipboardText ?? string.Empty; }
            catch { text = string.Empty; }
            input = input with { ClipboardText = text };
        }
        EventReceived?.Invoke(input);
    }

    private void OnKeyUp(IKeyboard device, Silk.NET.Input.Key key, int code) => EventReceived?.Invoke(
        InputEvent.KeyChange((Key)key, false) with { Modifiers = ModifiersOf(device), HasModifierSnapshot = true });
    private void OnCharacter(IKeyboard device, char character)
    {
        // Under SDL, SdlTextEditing delivers full UTF-8 SDL_TEXTINPUT strings (preserving surrogate pairs like emoji)
        // directly; skip Silk's KeyChar so characters are never typed twice.
        if (DesktopWindow.UsesSdl && SdlTextEditing.HandlesTextInput)
            return;

        EventReceived?.Invoke(InputEvent.Typed(CharToString(character)));
    }
    private void OnTextEntered(string text) => EventReceived?.Invoke(InputEvent.Typed(text));

    private void OnMove(IMouse device, Vector2 position) => EventReceived?.Invoke(InputEvent.Pointer(InputEventKind.PointerMove, toPixels(position)));
    private void OnMouseDown(IMouse device, Silk.NET.Input.MouseButton button) => EventReceived?.Invoke(InputEvent.Pointer(InputEventKind.PointerDown, toPixels(device.Position), button: (MouseButton)button));
    private void OnMouseUp(IMouse device, Silk.NET.Input.MouseButton button) => EventReceived?.Invoke(InputEvent.Pointer(InputEventKind.PointerUp, toPixels(device.Position), button: (MouseButton)button));
    private void OnScroll(IMouse device, ScrollWheel wheel)
    {
        // Under Wayland, WaylandTouchpad already emitted the exact 1:1 pixel touchpad scroll with phase;
        // drain MacScrollWatch's turn queue to stay aligned and drop SDL's duplicate wheel copy.
        if (OperatingSystem.IsLinux() && WaylandTouchpad.SuppressesSdlWheel)
        {
            if (DesktopWindow.UsesSdl && MacScrollWatch.Active)
                MacScrollWatch.TryTake(wheel.X, wheel.Y, out _);
            return;
        }

        // GLFW (Windows) stays as it was, notches. Under SDL Silk only says the whole notches SDL has added up, so the turn
        // is the one the event watch saw (MacScrollWatch): a Mac's says whether a trackpad or Magic Mouse made it, and its
        // points; elsewhere SDL's fractional deltas are a trackpad's or momentum's
        ScrollTurn turn = Turn(wheel);
        if (turn.X == 0.0f && turn.Y == 0.0f)
            return;

        Raise(new InputEvent
        {
            Kind = InputEventKind.Scroll, ScrollY = turn.Y, ScrollX = turn.X,
            ScrollPrecise = turn.Precise, Position = toPixels(device.Position), Timestamp = Stopwatch.GetTimestamp()
        });
    }

    private static ScrollTurn Turn(ScrollWheel wheel)
    {
        if (!DesktopWindow.UsesSdl)
            return new ScrollTurn(wheel.X, wheel.Y, false);

        if (MacScrollWatch.Active && MacScrollWatch.TryTake(wheel.X, wheel.Y, out ScrollTurn turn))
            return OperatingSystem.IsMacOS() ? turn : turn with { Precise = PreciseScroll.LooksPrecise(turn.X, turn.Y) };

        return new ScrollTurn(wheel.X, wheel.Y, PreciseScroll.LooksPrecise(wheel.X, wheel.Y));
    }

    public void Dispose()
    {
        if (sdlTextHandler is not null)
            SdlTextEditing.Uninstall(sdlTextHandler);
        foreach (var keyboard in keyboards)
        {
            keyboard.KeyDown -= OnKeyDown;
            keyboard.KeyUp -= OnKeyUp;
            if (keyboard is GlfwKeyboard { UsesWholeText: true } glfw)
                glfw.TextEntered -= OnTextEntered;
            else
                keyboard.KeyChar -= OnCharacter;
        }
        foreach (var mouse in mice)
        {
            mouse.MouseMove -= OnMove;
            mouse.MouseDown -= OnMouseDown;
            mouse.MouseUp -= OnMouseUp;
            mouse.Scroll -= OnScroll;
        }
    }

    private static bool PrimaryHeld(IKeyboard keyboard) => Keyboard.PrimaryIsCommand
        ? keyboard.IsKeyPressed(Silk.NET.Input.Key.SuperLeft) || keyboard.IsKeyPressed(Silk.NET.Input.Key.SuperRight)
        : keyboard.IsKeyPressed(Silk.NET.Input.Key.ControlLeft) || keyboard.IsKeyPressed(Silk.NET.Input.Key.ControlRight);

    private static KeyModifiers ModifiersOf(IKeyboard keyboard) =>
        (Held(keyboard, Silk.NET.Input.Key.ControlLeft, Silk.NET.Input.Key.ControlRight) ? KeyModifiers.Control : 0) |
        (Held(keyboard, Silk.NET.Input.Key.ShiftLeft, Silk.NET.Input.Key.ShiftRight) ? KeyModifiers.Shift : 0) |
        (Held(keyboard, Silk.NET.Input.Key.AltLeft, Silk.NET.Input.Key.AltRight) ? KeyModifiers.Alt : 0) |
        (Held(keyboard, Silk.NET.Input.Key.SuperLeft, Silk.NET.Input.Key.SuperRight) ? KeyModifiers.Super : 0);

    private static bool Held(IKeyboard keyboard, Silk.NET.Input.Key left, Silk.NET.Input.Key right) =>
        keyboard.IsKeyPressed(left) || keyboard.IsKeyPressed(right);
}
