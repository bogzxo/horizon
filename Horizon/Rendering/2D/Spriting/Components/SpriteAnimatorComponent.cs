using Horizon.Core;
using Horizon.Core.Components;

namespace Horizon.Rendering.Spriting.Components;

/// <summary>A named 2D sprite animation clip with per-frame durations, playback mode, and frame events.</summary>
public sealed class SpriteAnimationClip
{
    public string Name { get; }
    public int FrameCount { get; }
    public float DefaultFrameDuration { get; }
    public float[]? FrameDurations { get; }
    public SpriteAnimationPlayback PlaybackMode { get; }
    public Dictionary<int, Action>? FrameEvents { get; }

    public SpriteAnimationClip(
        string name,
        int frameCount,
        float defaultFrameDuration = 0.1f,
        SpriteAnimationPlayback playbackMode = SpriteAnimationPlayback.Loop,
        float[]? frameDurations = null,
        Dictionary<int, Action>? frameEvents = null)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(name);
        Name = name;
        FrameCount = Math.Max(1, frameCount);
        DefaultFrameDuration = MathF.Max(0.0001f, defaultFrameDuration);
        PlaybackMode = playbackMode;
        FrameDurations = frameDurations;
        FrameEvents = frameEvents;
    }

    public float GetFrameDuration(int frameIndex)
    {
        if (FrameDurations is { Length: > 0 } d && frameIndex >= 0 && frameIndex < d.Length && d[frameIndex] > 0.0f)
            return d[frameIndex];
        return DefaultFrameDuration;
    }
}

/// <summary>Condition transition between two clips in a <see cref="SpriteAnimatorComponent"/>.</summary>
public sealed record SpriteAnimationTransition(
    string FromState,
    string ToState,
    Func<SpriteAnimatorComponent, bool> Condition,
    bool WaitForFinish = false);

/// <summary>
/// Data-driven 2D sprite animation controller & state machine component.
/// Supports named clips, per-frame durations, Loop/Once/PingPong/Reverse modes, frame events,
/// parameter bags (bool/float/int/trigger), and automatic state transitions.
/// Automatically drives a sibling <see cref="SpriteRendererComponent"/> or owning <see cref="Sprite"/> if present.
/// </summary>
public sealed class SpriteAnimatorComponent : GameComponent
{
    private readonly Dictionary<string, SpriteAnimationClip> _clips = new(StringComparer.Ordinal);
    private readonly List<SpriteAnimationTransition> _transitions = [];
    private readonly Dictionary<string, bool> _bools = new(StringComparer.Ordinal);
    private readonly Dictionary<string, float> _floats = new(StringComparer.Ordinal);
    private readonly Dictionary<string, int> _ints = new(StringComparer.Ordinal);
    private readonly HashSet<string> _triggers = new(StringComparer.Ordinal);

    private SpriteAnimationClip? _activeClip;
    private float _frameTimer;
    private int _currentFrame;
    private int _direction = 1;
    private bool _finished;

    public override ComponentCapabilities Capabilities => ComponentCapabilities.UpdateState;

    /// <summary>Global playback speed multiplier.</summary>
    [Inspect(0.0f, 10.0f)]
    public float Speed { get; set; } = 1.0f;

    /// <summary>Whether playback is currently advancing.</summary>
    [Inspect]
    public bool Playing { get; set; } = true;

    /// <summary>Currently active state/clip name.</summary>
    [Inspect]
    public string CurrentState => _activeClip?.Name ?? string.Empty;

    /// <summary>Current 0-based frame index within <see cref="CurrentState"/>.</summary>
    public int CurrentFrame => _currentFrame;

    /// <summary>True when a <see cref="SpriteAnimationPlayback.Once"/> clip has completed.</summary>
    public bool IsFinished => _finished;

    /// <summary>Raised when the active frame index changes: (stateName, frameIndex).</summary>
    public event Action<string, int>? FrameChanged;

    /// <summary>Raised when a clip completes a cycle or ends: (stateName).</summary>
    public event Action<string>? ClipCompleted;

    /// <summary>Raised when transitioning from one state to another: (fromState, toState).</summary>
    public event Action<string, string>? StateChanged;

    public SpriteAnimatorComponent AddClip(SpriteAnimationClip clip)
    {
        ArgumentNullException.ThrowIfNull(clip);
        _clips[clip.Name] = clip;
        if (_activeClip is null)
            Play(clip.Name, restart: true);
        return this;
    }

    public SpriteAnimatorComponent AddTransition(
        string fromState,
        string toState,
        Func<SpriteAnimatorComponent, bool> condition,
        bool waitForFinish = false)
    {
        ArgumentNullException.ThrowIfNull(condition);
        _transitions.Add(new SpriteAnimationTransition(fromState, toState, condition, waitForFinish));
        return this;
    }

    public void SetBool(string name, bool value) => _bools[name] = value;
    public bool GetBool(string name) => _bools.TryGetValue(name, out bool v) && v;

    public void SetFloat(string name, float value) => _floats[name] = value;
    public float GetFloat(string name) => _floats.TryGetValue(name, out float v) ? v : 0.0f;

    public void SetInt(string name, int value) => _ints[name] = value;
    public int GetInt(string name) => _ints.TryGetValue(name, out int v) ? v : 0;

    public void SetTrigger(string name) => _triggers.Add(name);
    public bool ConsumeTrigger(string name) => _triggers.Remove(name);
    public bool HasTrigger(string name) => _triggers.Contains(name);

    /// <summary>Switches to <paramref name="clipName"/>. Returns false if no clip with that name is registered.</summary>
    public bool Play(string clipName, bool restart = false)
    {
        if (!_clips.TryGetValue(clipName, out SpriteAnimationClip? clip))
            return false;

        if (!restart && ReferenceEquals(_activeClip, clip) && !_finished)
            return true;

        string prevName = _activeClip?.Name ?? string.Empty;
        _activeClip = clip;
        _frameTimer = 0.0f;
        _finished = false;

        if (clip.PlaybackMode == SpriteAnimationPlayback.Reverse)
        {
            _currentFrame = clip.FrameCount - 1;
            _direction = -1;
        }
        else
        {
            _currentFrame = 0;
            _direction = 1;
        }

        SyncTargetSprite(switchAnimation: true);
        FireFrameEvent(clip, _currentFrame);

        if (!string.Equals(prevName, clip.Name, StringComparison.Ordinal))
            StateChanged?.Invoke(prevName, clip.Name);

        return true;
    }

    public override void UpdateState(float dt)
    {
        if (_activeClip is null)
            return;

        EvaluateTransitions();

        if (!Playing || _finished || Speed <= 0.0f || dt <= 0.0f)
            return;

        SpriteAnimationClip clip = _activeClip;
        if (clip.FrameCount < 2)
        {
            if (clip.PlaybackMode == SpriteAnimationPlayback.Once)
            {
                _frameTimer += dt * Speed;
                if (_frameTimer >= clip.GetFrameDuration(0))
                {
                    _finished = true;
                    ClipCompleted?.Invoke(clip.Name);
                    EvaluateTransitions();
                }
            }
            return;
        }

        _frameTimer += dt * Speed;
        int guard = 0;
        while (guard++ < 64 && !_finished)
        {
            float duration = clip.GetFrameDuration(_currentFrame);
            if (_frameTimer < duration)
                break;

            _frameTimer -= duration;
            int prev = _currentFrame;

            switch (clip.PlaybackMode)
            {
                case SpriteAnimationPlayback.Loop:
                    _currentFrame = (_currentFrame + 1) % clip.FrameCount;
                    if (_currentFrame != prev) OnFrameAdvanced(clip);
                    if (_currentFrame == 0) ClipCompleted?.Invoke(clip.Name);
                    break;

                case SpriteAnimationPlayback.Once:
                    if (_currentFrame + 1 >= clip.FrameCount)
                    {
                        _currentFrame = clip.FrameCount - 1;
                        _frameTimer = 0.0f;
                        _finished = true;
                        ClipCompleted?.Invoke(clip.Name);
                        EvaluateTransitions();
                        return;
                    }
                    _currentFrame++;
                    OnFrameAdvanced(clip);
                    break;

                case SpriteAnimationPlayback.Reverse:
                    _currentFrame = _currentFrame - 1 < 0 ? clip.FrameCount - 1 : _currentFrame - 1;
                    if (_currentFrame != prev) OnFrameAdvanced(clip);
                    if (_currentFrame == clip.FrameCount - 1) ClipCompleted?.Invoke(clip.Name);
                    break;

                case SpriteAnimationPlayback.PingPong:
                    int next = _currentFrame + _direction;
                    if (next >= clip.FrameCount)
                    {
                        _direction = -1;
                        next = Math.Max(0, clip.FrameCount - 2);
                        ClipCompleted?.Invoke(clip.Name);
                    }
                    else if (next < 0)
                    {
                        _direction = 1;
                        next = Math.Min(clip.FrameCount - 1, 1);
                        ClipCompleted?.Invoke(clip.Name);
                    }
                    _currentFrame = next;
                    if (_currentFrame != prev) OnFrameAdvanced(clip);
                    break;
            }
        }
    }

    private void OnFrameAdvanced(SpriteAnimationClip clip)
    {
        SyncTargetSprite(switchAnimation: false);
        FireFrameEvent(clip, _currentFrame);
        FrameChanged?.Invoke(clip.Name, _currentFrame);
    }

    private static void FireFrameEvent(SpriteAnimationClip clip, int frame)
    {
        if (clip.FrameEvents is not null && clip.FrameEvents.TryGetValue(frame, out Action? handler))
            handler?.Invoke();
    }

    private void EvaluateTransitions()
    {
        if (_activeClip is null || _transitions.Count == 0)
            return;

        string current = _activeClip.Name;
        for (int i = 0; i < _transitions.Count; i++)
        {
            SpriteAnimationTransition t = _transitions[i];
            bool matchesFrom = t.FromState == "*" || string.Equals(t.FromState, current, StringComparison.Ordinal);
            if (!matchesFrom) continue;
            if (string.Equals(t.ToState, current, StringComparison.Ordinal)) continue;
            if (t.WaitForFinish && !_finished) continue;

            if (t.Condition(this))
            {
                Play(t.ToState, restart: true);
                break;
            }
        }
    }

    private void SyncTargetSprite(bool switchAnimation)
    {
        if (_activeClip is null || Parent is null) return;

        Sprite? target = Parent as Sprite ?? Parent.GetComponent<SpriteRendererComponent>()?.Proxy;
        if (target is null) return;

        target.Animated = false;
        if (switchAnimation && target.IsConfigured && target.FrameName != _activeClip.Name)
            target.SetAnimation(_activeClip.Name);
        target.Frame = _currentFrame;
    }
}
