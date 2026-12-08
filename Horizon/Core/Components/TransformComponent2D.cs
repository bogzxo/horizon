using System.Numerics;
using Horizon.Rendering;

namespace Horizon.Core.Components;

/// <summary>
/// Where something is in a flat world, which way it is turned and how big it is.
/// <para>
/// The model matrix is only worked out when it is asked for after something changed, not on every change. Moving
/// something about a few times in an update costs nothing more than moving it once.
/// </para>
/// </summary>
public sealed class TransformComponent2D : GameComponent
{
    public override ComponentCapabilities Capabilities => ComponentCapabilities.None;
    private Vector2 pos;

    // In degrees
    private float rot;

    private Vector2 size = Vector2.One;
    private Vector2 localScale = Vector2.One;
    private float zOffset;
    private Origin origin = Origin.Center;
    private bool inheritParentTransform = true;

    private Matrix4x4 modelMatrix;
    private Vector2 cachedWorldPos;
    private float cachedWorldRot;
    private Vector2 cachedWorldScale = Vector2.One;
    private TransformComponent2D? cachedParent;
    private int cachedParentVersion = -1;
    private int localVersion = 1;
    private volatile bool dirty = true;

    /// <summary>
    /// How often something has been put somewhere else rather than moved there, see <see cref="Snap"/>. Whatever draws
    /// the thing between two ticks doesn't show it on its way across a snap.
    /// </summary>
    public int Epoch { get; private set; }

    /// <summary>When true (default), composes position, rotation, and scale with the nearest ancestor's <see cref="TransformComponent2D"/>.</summary>
    [Inspect]
    public bool InheritParentTransform
    {
        get => inheritParentTransform;
        set
        {
            if (inheritParentTransform == value) return;
            inheritParentTransform = value;
            MarkDirty();
        }
    }

    /// <summary>Monotonic hierarchy version incorporating ancestor versions so children detect parent movement in O(1).</summary>
    internal int HierarchyVersion
    {
        get
        {
            if (inheritParentTransform && TryGetParentTransform(out TransformComponent2D? parent))
                return HashCode.Combine(localVersion, parent!.HierarchyVersion);
            return localVersion;
        }
    }

    private void MarkDirty()
    {
        localVersion++;
        dirty = true;
    }

    private bool TryGetParentTransform(out TransformComponent2D? parentTransform)
    {
        Entity? cursor = Parent?.Parent;
        while (cursor is not null)
        {
            if (cursor.TryGetComponent(out TransformComponent2D found))
            {
                parentTransform = found;
                return true;
            }
            cursor = cursor.Parent;
        }

        parentTransform = null;
        return false;
    }

    private void EnsureResolved()
    {
        TransformComponent2D? parent = inheritParentTransform && TryGetParentTransform(out TransformComponent2D? found) ? found : null;
        int parentVersion = parent is not null ? parent.HierarchyVersion : 0;

        if (!dirty && ReferenceEquals(parent, cachedParent) && parentVersion == cachedParentVersion)
            return;

        if (parent is not null)
        {
            parent.EnsureResolved();
            Vector2 pPos = parent.cachedWorldPos;
            float pRot = parent.cachedWorldRot;
            Vector2 pScale = parent.cachedWorldScale;

            Vector2 scaledLocal = pos * pScale;
            if (pRot != 0.0f)
            {
                float rad = float.DegreesToRadians(pRot);
                float cos = MathF.Cos(rad), sin = MathF.Sin(rad);
                cachedWorldPos = new Vector2(
                    pPos.X + scaledLocal.X * cos - scaledLocal.Y * sin,
                    pPos.Y + scaledLocal.X * sin + scaledLocal.Y * cos);
            }
            else
            {
                cachedWorldPos = pPos + scaledLocal;
            }

            cachedWorldRot = pRot + rot;
            cachedWorldScale = pScale * localScale;
        }
        else
        {
            cachedWorldPos = pos;
            cachedWorldRot = rot;
            cachedWorldScale = localScale;
        }

        modelMatrix = ComputeModelMatrix(cachedWorldPos, cachedWorldRot, size * cachedWorldScale);
        cachedParent = parent;
        cachedParentVersion = parentVersion;
        dirty = false;
    }

    /// <summary>
    /// How far along Z it sits. For when two things at the same depth fight over who is in front.
    /// </summary>
    public float ZOffset
    {
        get => zOffset;
        set
        {
            zOffset = value;
            MarkDirty();
        }
    }

    /// <summary>
    /// Which point of the thing its position is the position of, its middle unless said otherwise.
    /// </summary>
    public Origin Origin
    {
        get => origin;
        set
        {
            origin = value;
            MarkDirty();
        }
    }

    private Vector2 GetOriginOffset()
    {
        // The quad everything is drawn as goes from -0.5 to 0.5 either way
        return origin switch
        {
            Origin.Center => new Vector2(0f, 0f),

            // Pinned by its right edge, so the rest of it is to the left of where it is
            Origin.Right => new Vector2(-0.5f, 0f),
            Origin.Left => new Vector2(0.5f, 0f),

            // Up is up, the world has its Y going up
            Origin.Top => new Vector2(0f, -0.5f),
            Origin.Bottom => new Vector2(0f, 0.5f),

            Origin.TopLeft => new Vector2(0.5f, -0.5f),
            Origin.TopRight => new Vector2(-0.5f, -0.5f),
            Origin.BottomLeft => new Vector2(0.5f, 0.5f),
            Origin.BottomRight => new Vector2(-0.5f, 0.5f),

            _ => Vector2.Zero
        };
    }

    /// <summary>
    /// Helper method to work the model matrix out from the world position, rotation, effective size and origin.
    /// Origin offset, then scale, then rotation, then the position in the world.
    /// </summary>
    private Matrix4x4 ComputeModelMatrix(Vector2 worldPos, float worldRot, Vector2 effectiveSize)
    {
        Vector2 originOffset = GetOriginOffset();
        float radians = float.DegreesToRadians(worldRot);
        float cos = MathF.Cos(radians), sin = MathF.Sin(radians);

        // The same as translate * scale * rotate * translate, written out. A 2D transform has six numbers worth working out, the other ten are along for the ride
        float ax = effectiveSize.X * cos, ay = effectiveSize.X * sin;
        float bx = -effectiveSize.Y * sin, by = effectiveSize.Y * cos;
        float ox = originOffset.X, oy = originOffset.Y;

        return new Matrix4x4(
            ax, ay, 0.0f, 0.0f,
            bx, by, 0.0f, 0.0f,
            0.0f, 0.0f, 1.0f, 0.0f,
            ox * ax + oy * bx + worldPos.X, ox * ay + oy * by + worldPos.Y, zOffset, 1.0f);
    }

    /// <summary>
    /// The matrix that puts the unit quad where the thing is, turned and sized. Worked out the first time it is asked for after a change.
    /// </summary>
    public Matrix4x4 ModelMatrix
    {
        get
        {
            EnsureResolved();
            return modelMatrix;
        }
    }

    /// <summary>Alias for <see cref="ModelMatrix"/> representing the resolved world-space transform matrix.</summary>
    public Matrix4x4 WorldMatrix => ModelMatrix;

    /// <summary>
    /// Position in local space (or world space when unparented or when <see cref="InheritParentTransform"/> is false).
    /// </summary>
    public Vector2 Position
    {
        get => pos;
        set
        {
            pos = value;
            MarkDirty();
        }
    }

    /// <summary>Local-space position relative to the parent entity's <see cref="TransformComponent2D"/>.</summary>
    public Vector2 LocalPosition
    {
        get => pos;
        set => Position = value;
    }

    /// <summary>World-space position composed through all ancestor transforms.</summary>
    public Vector2 WorldPosition
    {
        get
        {
            EnsureResolved();
            return cachedWorldPos;
        }
        set
        {
            if (inheritParentTransform && TryGetParentTransform(out TransformComponent2D? parent))
            {
                pos = parent!.InverseTransformPoint(value);
                MarkDirty();
            }
            else
            {
                Position = value;
            }
        }
    }

    /// <summary>
    /// Which way it is turned, in degrees, anticlockwise, in local space.
    /// </summary>
    public float Rotation
    {
        get => rot;
        set
        {
            rot = value;
            MarkDirty();
        }
    }

    /// <summary>Local-space rotation in degrees, anticlockwise.</summary>
    public float LocalRotation
    {
        get => rot;
        set => Rotation = value;
    }

    /// <summary>World-space rotation in degrees, composed through all ancestor transforms.</summary>
    public float WorldRotation
    {
        get
        {
            EnsureResolved();
            return cachedWorldRot;
        }
        set
        {
            if (inheritParentTransform && TryGetParentTransform(out TransformComponent2D? parent))
            {
                rot = value - parent!.WorldRotation;
                MarkDirty();
            }
            else
            {
                Rotation = value;
            }
        }
    }

    /// <summary>Hierarchical local scale multiplier (default (1, 1)), propagated to children without conflating with quad <see cref="Size"/>.</summary>
    [Inspect]
    public Vector2 LocalScale
    {
        get => localScale;
        set
        {
            localScale = value;
            MarkDirty();
        }
    }

    /// <summary>World-space scale composed through all ancestor transforms.</summary>
    public Vector2 WorldScale
    {
        get
        {
            EnsureResolved();
            return cachedWorldScale;
        }
        set
        {
            if (inheritParentTransform && TryGetParentTransform(out TransformComponent2D? parent))
            {
                Vector2 pScale = parent!.WorldScale;
                localScale = new Vector2(
                    MathF.Abs(pScale.X) > 1e-6f ? value.X / pScale.X : value.X,
                    MathF.Abs(pScale.Y) > 1e-6f ? value.Y / pScale.Y : value.Y);
                MarkDirty();
            }
            else
            {
                LocalScale = value;
            }
        }
    }

    /// <summary>Transforms a point from this entity's local space into world space.</summary>
    public Vector2 TransformPoint(Vector2 localPoint)
    {
        EnsureResolved();
        Vector2 scaled = localPoint * cachedWorldScale;
        if (cachedWorldRot == 0.0f)
            return cachedWorldPos + scaled;

        float rad = float.DegreesToRadians(cachedWorldRot);
        float cos = MathF.Cos(rad), sin = MathF.Sin(rad);
        return new Vector2(
            cachedWorldPos.X + scaled.X * cos - scaled.Y * sin,
            cachedWorldPos.Y + scaled.X * sin + scaled.Y * cos);
    }

    /// <summary>Transforms a point from world space into this entity's local space.</summary>
    public Vector2 InverseTransformPoint(Vector2 worldPoint)
    {
        EnsureResolved();
        Vector2 delta = worldPoint - cachedWorldPos;
        if (cachedWorldRot != 0.0f)
        {
            float rad = float.DegreesToRadians(-cachedWorldRot);
            float cos = MathF.Cos(rad), sin = MathF.Sin(rad);
            delta = new Vector2(delta.X * cos - delta.Y * sin, delta.X * sin + delta.Y * cos);
        }

        return new Vector2(
            MathF.Abs(cachedWorldScale.X) > 1e-6f ? delta.X / cachedWorldScale.X : delta.X,
            MathF.Abs(cachedWorldScale.Y) > 1e-6f ? delta.Y / cachedWorldScale.Y : delta.Y);
    }

    /// <summary>
    /// Puts the thing so that its top left corner is at a position, rather than its middle.
    /// </summary>
    public void SetPositionRelativeToOrigin(Vector2 position)
    {
        Position = position + size / new Vector2(2, -2);
    }

    /// <summary>
    /// How big it is, in units of the world.
    /// </summary>
    public Vector2 Size
    {
        get => size;
        set
        {
            size = value;
            MarkDirty();
        }
    }

    /// <summary>
    /// Says that the thing was put where it is rather than moved there (a respawn, a reset), so it isn't drawn on its way
    /// from where it was in the frames that show the moment in between. Simulation thread.
    /// </summary>
    public void Snap() => Epoch++;

    /// <summary>
    /// Nothing to make on the GPU, the matrix is just worked out afresh the first time it is wanted.
    /// </summary>
    public override void Initialize()
    {
        MarkDirty();
    }
}
