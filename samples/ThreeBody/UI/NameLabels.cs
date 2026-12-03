using System.Numerics;

using Horizon.Rendering;
using Horizon.UI;
using Horizon.UI.Components;

using ThreeBody.Rendering;
using ThreeBody.Simulation;

namespace ThreeBody.UI;

/// <summary>Body names drawn as small labels next to the bodies, a pool of labels moved every frame.</summary>
public sealed class NameLabels
{
    private readonly List<Label> labels = new();
    private readonly UIModule module;

    public bool Visible { get; set; } = true;

    public NameLabels(UICompositor ui)
    {
        module = ui.CreateModule();
    }

    /// <summary>Place one label per body, beside where it is drawn.</summary>
    /// <param name="centre">The middle of the view.</param>
    /// <param name="span">View units across the height of the window.</param>
    public void Update(NBodySystem sim, FrameView frame, Vector2 centre, float span, Vector2 viewport)
    {
        float upp = span / MathF.Max(1.0f, viewport.Y);
        var bodies = sim.Bodies;

        while (labels.Count < bodies.Count)
        {
            var label = new Label("") { Anchor = Origin.TopLeft, TextScale = 0.2f };
            module.AddComponent(label);
            labels.Add(label);
        }

        for (int i = 0; i < labels.Count; i++)
        {
            var label = labels[i];
            if (!Visible || i >= bodies.Count) { label.Visible = false; continue; }

            var b = bodies[i];
            float radius = BodyRenderer.DrawRadius(b, frame.Now.Zoom);
            var at = frame.Now.ToView(b.X, b.Y) + new Vector2(radius * 1.2f + 4.0f * upp);
            float px = viewport.X * 0.5f + (at.X - centre.X) / upp;
            float py = viewport.Y * 0.5f + (at.Y - centre.Y) / upp;   // from the bottom
            label.Visible = px > -50.0f && px < viewport.X + 50.0f && py > -50.0f && py < viewport.Y + 50.0f;
            label.Text = b.Escaped ? b.Name + " (gone)" : b.Name;
            label.Color = new Vector4(b.Color.X * 0.5f + 0.5f, b.Color.Y * 0.5f + 0.5f, b.Color.Z * 0.5f + 0.5f, 0.9f);
            label.Position = new Vector2(px, py - viewport.Y);
        }
    }
}
