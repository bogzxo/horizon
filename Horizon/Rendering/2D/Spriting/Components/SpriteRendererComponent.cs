using System.Numerics;

using Horizon.Core;
using Horizon.Core.Components;

namespace Horizon.Rendering.Spriting.Components;

/// <summary>
/// Composable 2D sprite renderer component that attaches to any <see cref="Entity"/> with a
/// <see cref="TransformComponent2D"/>, allowing entity composition without subclassing <see cref="Sprite"/>.
/// Synchronizes world transform, tint, sorting, flip, and animation state to an underlying <see cref="Sprite"/>
/// registered with the nearest <see cref="SpriteBatch"/>.
/// </summary>
public sealed class SpriteRendererComponent : GameComponent, IDisposable
{
    private Sprite? _proxy;
    private SpriteBatch? _batch;

    public override ComponentCapabilities Capabilities => ComponentCapabilities.UpdateState;

    /// <summary>Optional asset path (texture, sprite sheet, or atlas definition) serialized in <c>.scene.hor</c>.</summary>
    [Inspect]
    public string AssetPath { get; set; } = string.Empty;

    /// <summary>Named animation or sprite region within the configured sheet/atlas.</summary>
    [Inspect]
    public string SpriteName { get; set; } = string.Empty;

    /// <summary>Multiplicative RGBA color tint.</summary>
    [Inspect(Color = true)]
    public Vector4 Tint { get; set; } = Vector4.One;

    /// <summary>Coarse 2D draw layer (lower draws behind higher).</summary>
    [Inspect]
    public int SortingLayer { get; set; }

    /// <summary>Fine draw order within <see cref="SortingLayer"/>.</summary>
    [Inspect]
    public int OrderInLayer { get; set; }

    /// <summary>When true, sorts by descending world Y within the same layer/order.</summary>
    [Inspect]
    public bool YSort { get; set; }

    /// <summary>Horizontal flip without altering the owning entity's <see cref="TransformComponent2D"/>.</summary>
    [Inspect]
    public bool FlipX { get; set; }

    /// <summary>Vertical flip without altering the owning entity's <see cref="TransformComponent2D"/>.</summary>
    [Inspect]
    public bool FlipY { get; set; }

    /// <summary>Smooth texel filtering for non-integer pixel scales.</summary>
    [Inspect]
    public bool Smooth { get; set; }

    /// <summary>Whether this sprite casts shadows in <see cref="DeferredRenderer2D"/>.</summary>
    [Inspect]
    public bool CastsShadows { get; set; }

    /// <summary>Blend mode hint for sprite rendering.</summary>
    [Inspect]
    public SpriteBlendMode BlendMode { get; set; } = SpriteBlendMode.Alpha;

    /// <summary>Optional 9-slice border (Left, Top, Right, Bottom) in texels for scalable world sprites.</summary>
    [Inspect]
    public Vector4 NineSliceBorder { get; set; }

    /// <summary>Underlying bound <see cref="Sprite"/> when configured with a sheet or atlas.</summary>
    [HideInInspector]
    public Sprite? Proxy => _proxy;

    /// <summary>Binds this component to a <see cref="SpriteBatch"/> and <see cref="SpriteSheet"/>.</summary>
    public void BindSpriteSheet(SpriteBatch batch, SpriteSheet sheet, string name)
    {
        ArgumentNullException.ThrowIfNull(batch);
        ArgumentNullException.ThrowIfNull(sheet);

        EnsureProxy(batch);
        SpriteName = name;
        _proxy!.ConfigureSpriteSheet(sheet, name);
        SyncProxy();
    }

    /// <summary>Binds this component to a <see cref="SpriteBatch"/> and <see cref="TextureAtlas"/> definition.</summary>
    public bool BindAtlas(SpriteBatch batch, TextureAtlas atlas, SpriteSheetDefinition definition, string name, string? theme = null)
    {
        ArgumentNullException.ThrowIfNull(batch);
        ArgumentNullException.ThrowIfNull(atlas);
        ArgumentNullException.ThrowIfNull(definition);

        EnsureProxy(batch);
        SpriteName = name;
        bool ok = _proxy!.ConfigureAtlas(atlas, definition, name, theme);
        SyncProxy();
        return ok;
    }

    private void EnsureProxy(SpriteBatch batch)
    {
        if (_proxy is not null && !ReferenceEquals(_batch, batch))
        {
            _batch?.Remove(_proxy);
            _batch = null;
        }

        if (_proxy is null)
        {
            Vector2 initialSize = Parent?.GetComponent<TransformComponent2D>()?.Size ?? Vector2.One;
            _proxy = new Sprite(initialSize);
        }

        if (!ReferenceEquals(_batch, batch))
        {
            _batch = batch;
            _batch.Add(_proxy);
        }
    }

    /// <summary>Pushes current component and owning entity transform properties onto the proxy <see cref="Sprite"/>.</summary>
    public void SyncProxy()
    {
        if (_proxy is null) return;

        bool active = Enabled && (Parent?.Enabled ?? true);
        _proxy.Enabled = active;
        _proxy.Tint = Tint;
        _proxy.SortingLayer = SortingLayer;
        _proxy.OrderInLayer = OrderInLayer;
        _proxy.YSort = YSort;
        _proxy.Smooth = Smooth;
        _proxy.CastsShadows = CastsShadows;
        _proxy.BlendMode = BlendMode;

        if (!string.IsNullOrEmpty(SpriteName) && _proxy.FrameName != SpriteName && _proxy.IsConfigured)
            _proxy.SetAnimation(SpriteName);

        if (Parent is not null && Parent.TryGetComponent(out TransformComponent2D t))
        {
            _proxy.Transform.InheritParentTransform = false;
            _proxy.Transform.Position = t.WorldPosition;
            _proxy.Transform.Rotation = t.WorldRotation;
            _proxy.Transform.ZOffset = t.ZOffset;
            _proxy.Transform.Origin = t.Origin;

            Vector2 effectiveSize = t.Size * t.WorldScale;
            if (FlipX) effectiveSize.X = -MathF.Abs(effectiveSize.X);
            else effectiveSize.X = MathF.Abs(effectiveSize.X);

            if (FlipY) effectiveSize.Y = -MathF.Abs(effectiveSize.Y);
            else effectiveSize.Y = MathF.Abs(effectiveSize.Y);

            _proxy.Transform.Size = effectiveSize;
        }
    }

    public override void UpdateState(float dt)
    {
        if (_proxy is null) return;
        SyncProxy();
        _proxy.UpdateState(dt);
    }

    public void Dispose()
    {
        if (_proxy is not null)
        {
            _batch?.Remove(_proxy);
            _proxy.Dispose();
            _proxy = null;
            _batch = null;
        }
    }
}
