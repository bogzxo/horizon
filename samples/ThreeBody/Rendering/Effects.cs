using System.Numerics;

using Horizon.Rendering.Primitives;

using ThreeBody.Simulation;

namespace ThreeBody.Rendering;

/// <summary>Short flashes and expanding rings where bodies collide.</summary>
public sealed class Effects
{
    private const float Lifetime = 1.1f;        // seconds an effect lives
    private const float FlashPart = 0.3f;       // share of the lifetime the flash is visible
    private const float RepeatWindow = 0.15f;   // seconds in which a nearby repeat contact is ignored
    private const int MaxActive = 64;

    private struct Effect
    {
        public float Age;
        public double X, Y;
        public float Size;
        public bool Merged;
    }

    private readonly List<Effect> active = new();

    public void Clear() => active.Clear();

    /// <summary>Ages the active effects by dt (real seconds) and drops the finished ones.</summary>
    public void Update(float dt)
    {
        for (int i = active.Count - 1; i >= 0; i--)
        {
            var e = active[i];
            e.Age += dt;
            if (e.Age >= Lifetime) active.RemoveAt(i);
            else active[i] = e;
        }
    }

    /// <summary>A contact to show.</summary>
    public void Add(in SimEvent ev)
    {
        if (ev.Kind == SimEventKind.Escape || active.Count >= MaxActive) return;
        foreach (var e in active)
            if (e.Age < RepeatWindow && Math.Abs(e.X - ev.X) + Math.Abs(e.Y - ev.Y) < 3.0 * ev.Size) return;
        active.Add(new Effect { X = ev.X, Y = ev.Y, Size = (float)ev.Size, Merged = ev.Kind == SimEventKind.Merge });
    }

    /// <summary>Writes the flash and rings of every active effect. upp is view units per pixel.</summary>
    public void Describe(ShapeList shapes, in Frame frame, float upp)
    {
        foreach (var e in active)
        {
            float t = Math.Clamp(e.Age / Lifetime, 0.0f, 1.0f);
            var p = frame.ToView(e.X, e.Y);
            float size = MathF.Max((float)(e.Size * frame.Zoom), upp * 7.0f);

            // Merges are white-gold, bounces cyan
            var rgb = e.Merged ? new Vector3(1.0f, 0.9f, 0.6f) : new Vector3(0.35f, 0.9f, 1.0f);

            if (t < FlashPart)
            {
                float f = 1.0f - t / FlashPart;
                shapes.FillCircle(p, size * 4.0f, new Vector4(rgb, f * 0.25f));
                shapes.FillCircle(p, size * (1.0f + 2.0f * t / FlashPart), new Vector4(1.0f, 1.0f, 1.0f, f * f));
            }

            // Two rings going out, the second behind the first
            for (int ring = 0; ring < 2; ring++)
            {
                float s = t - ring * 0.18f;
                if (s <= 0.0f) continue;
                shapes.Circle(p, size * (0.6f + 7.0f * s), upp * (2.5f - ring), new Vector4(rgb, (1.0f - t) * (ring == 0 ? 1.0f : 0.5f)));
            }
        }
    }
}
