// The few engine types the linked bridge sources name and that live in files too big to link.
// Their shape is copied from the engine (Graphics/Device/GraphicsDevice.ExternalMemory.cs and
// GraphicsEnums.cs), and the peer never makes an external texture handle: it only has to compile.

namespace Horizon.Graphics
{
    public enum ExternalMemoryTransportKind
    {
        None = 0,
        Win32NtHandle = 1,
        OpaqueFd = 2,
        MetalIoSurface = 3
    }

    public enum PixelFormat
    {
        Unknown = 0,
        Rgba8 = 1
    }

    public readonly record struct ExternalTextureHandle(
        ExternalMemoryTransportKind Kind,
        nint Handle,
        int SourceProcessId,
        ulong AllocationSize,
        uint Width,
        uint Height,
        PixelFormat Format,
        long Generation)
    {
        public bool IsValid => Kind != ExternalMemoryTransportKind.None && Handle != 0 && Width > 0 && Height > 0;
    }
}

namespace Horizon.Input
{
    /// <summary>The values of the engine's <c>ScrollPhase</c> (Input/PreciseScroll.cs, which holds more than this).</summary>
    public enum ScrollPhase : byte
    {
        None,
        Touching,
        Released,
        Momentum,
        MomentumEnded,
        MayBegin,
    }
}

namespace Horizon.Input
{
    /// <summary>Named by <c>InputEvent</c>; the peer sends no gamepad events.</summary>
    public sealed class GamepadDevice { }

    public readonly struct GamepadSnapshot { }
}

namespace Horizon.Engine.Bridge
{
    /// <summary>
    /// The part of the engine's <c>IBridgeTarget</c> (HorizonBridgeAgent.cs 23 to 62) that
    /// <c>GameAgentProtocol.Dispatch</c> reads, so the peer can run the engine's own dispatch on the
    /// same requests as the Rust agent and compare the answers.
    /// </summary>
    public interface IBridgeTarget
    {
        string SceneName { get; }
        long? SceneGeneration => null;
        bool Paused { get; set; }
        IGameAgent? GameAgent => null;
    }
}
