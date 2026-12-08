using System.Numerics;

using Horizon.Core;
using Horizon.Core.Components;

namespace Horizon.Audio;

/// <summary>Distance attenuation curve for 2D spatial audio.</summary>
public enum AudioRolloffMode
{
    Linear,
    Logarithmic
}

/// <summary>
/// Marks the active 2D audio listener position in a scene (attach to the player or camera).
/// </summary>
public sealed class AudioListener2D : GameComponent
{
    public static AudioListener2D? Active { get; private set; }

    public override ComponentCapabilities Capabilities => ComponentCapabilities.None;

    /// <summary>Resolved 2D world position of the listener.</summary>
    public Vector2 WorldPosition
    {
        get
        {
            if (Parent is not null && Parent.TryGetComponent(out TransformComponent2D t))
                return t.WorldPosition;
            if (Parent is Engine.Camera cam)
                return new Vector2(cam.Position.X, cam.Position.Y);
            return Vector2.Zero;
        }
    }

    public override void Initialize()
    {
        Active = this;
    }

    /// <summary>Explicitly sets this listener as the active global 2D listener.</summary>
    public void Activate() => Active = this;
}

/// <summary>
/// Composable 2D spatial audio source component computing distance attenuation and stereo panning
/// against the active <see cref="AudioListener2D"/> (or custom listener position) and driving <see cref="AudioMixer"/>.
/// </summary>
public sealed class AudioSource2D : GameComponent, IDisposable
{
    private SoundHandle _handle;

    public override ComponentCapabilities Capabilities => ComponentCapabilities.UpdateState;

    /// <summary>Audio clip asset path for scene serialization.</summary>
    [Inspect]
    public string SoundPath { get; set; } = string.Empty;

    /// <summary>Loaded sound asset to play.</summary>
    [HideInInspector]
    public Sound? Clip { get; set; }

    /// <summary>Target mixer (falls back to <see cref="AudioDevice.Current"/> mixer when null).</summary>
    [HideInInspector]
    public AudioMixer? Mixer { get; set; }

    /// <summary>Optional override listener position (when null, uses <see cref="AudioListener2D.Active"/>).</summary>
    [HideInInspector]
    public Func<Vector2>? ListenerPositionProvider { get; set; }

    [Inspect]
    public AudioBus Bus { get; set; } = AudioBus.Effects;

    [Inspect(0.0f, 2.0f)]
    public float Volume { get; set; } = 1.0f;

    [Inspect(0.25f, 4.0f)]
    public float Pitch { get; set; } = 1.0f;

    [Inspect]
    public bool Loop { get; set; }

    [Inspect]
    public bool Spatialize { get; set; } = true;

    [Inspect(0.0f, 5000.0f)]
    public float MinDistance { get; set; } = 64.0f;

    [Inspect(1.0f, 10000.0f)]
    public float MaxDistance { get; set; } = 800.0f;

    [Inspect(1.0f, 5000.0f)]
    public float PanSpread { get; set; } = 400.0f;

    [Inspect]
    public AudioRolloffMode Rolloff { get; set; } = AudioRolloffMode.Linear;

    /// <summary>True while this source has an active playing voice.</summary>
    public bool IsPlaying => !_handle.IsNone && ResolveMixer()?.IsPlaying(_handle) == true;

    /// <summary>Computes spatialized (attenuatedVolume, stereoPan) for a source/listener pair.</summary>
    public (float Volume, float Pan) ComputeSpatial(Vector2 sourcePos, Vector2 listenerPos)
    {
        if (!Spatialize)
            return (Volume, 0.0f);

        Vector2 delta = sourcePos - listenerPos;
        float dist = delta.Length();
        float minD = MathF.Max(0.0f, MinDistance);
        float maxD = MathF.Max(minD + 0.001f, MaxDistance);

        float attenuation;
        if (dist <= minD)
        {
            attenuation = 1.0f;
        }
        else if (dist >= maxD)
        {
            attenuation = 0.0f;
        }
        else if (Rolloff == AudioRolloffMode.Linear)
        {
            attenuation = 1.0f - (dist - minD) / (maxD - minD);
        }
        else
        {
            // Inverse-distance logarithmic rolloff normalized cleanly to 0 at MaxDistance
            float refD = MathF.Max(1.0f, minD);
            float raw = refD / MathF.Max(refD, dist);
            float floor = refD / maxD;
            attenuation = Math.Clamp((raw - floor) / MathF.Max(0.0001f, 1.0f - floor), 0.0f, 1.0f);
        }

        float pan = PanSpread > 0.001f ? Math.Clamp(delta.X / PanSpread, -1.0f, 1.0f) : 0.0f;
        return (Volume * attenuation, pan);
    }

    public SoundHandle Play()
    {
        AudioMixer? mixer = ResolveMixer();
        if (mixer is null || Clip is null)
            return default;

        Stop();
        (float vol, float pan) = ComputeSpatial(ResolveSourcePosition(), ResolveListenerPosition());
        _handle = mixer.Play(Clip, Bus, vol, Pitch, pan, Loop);
        return _handle;
    }

    public void Stop(float fadeSeconds = 0.0f)
    {
        if (_handle.IsNone) return;
        ResolveMixer()?.Stop(_handle, fadeSeconds);
        _handle = default;
    }

    public override void UpdateState(float dt)
    {
        if (_handle.IsNone) return;
        AudioMixer? mixer = ResolveMixer();
        if (mixer is null || !mixer.IsPlaying(_handle))
        {
            _handle = default;
            return;
        }

        (float vol, float pan) = ComputeSpatial(ResolveSourcePosition(), ResolveListenerPosition());
        mixer.SetVolume(_handle, vol);
        mixer.SetPan(_handle, pan);
        mixer.SetPitch(_handle, Pitch);
    }

    private AudioMixer? ResolveMixer() => Mixer ?? AudioDevice.Current?.Mixer;

    private Vector2 ResolveSourcePosition() =>
        Parent is not null && Parent.TryGetComponent(out TransformComponent2D t) ? t.WorldPosition : Vector2.Zero;

    private Vector2 ResolveListenerPosition()
    {
        if (ListenerPositionProvider is { } provider)
            return provider();
        if (AudioListener2D.Active is { } listener)
            return listener.WorldPosition;
        return Vector2.Zero;
    }

    public void Dispose() => Stop();
}
