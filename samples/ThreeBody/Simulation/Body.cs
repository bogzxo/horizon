using System.Numerics;

namespace ThreeBody.Simulation;

/// <summary>What a body is, which is how it's drawn and what the inspector says of it. The physics treats them all alike.</summary>
public enum BodyKind
{
    /// <summary>A glowing ball of no particular kind, what the classic presets and thrown bodies are.</summary>
    Body,
    Star,
    Planet,
    Moon,
    Asteroid,
    Craft,
    BlackHole
}

/// <summary>One gravitating body. Units are G = 1, see <see cref="UnitSystem"/> for what they stand for.</summary>
public sealed class Body
{
    public string Name = "";
    public BodyKind Kind = BodyKind.Body;
    public double Mass = 1.0;
    public double X, Y;
    public double VX, VY;
    public Vector4 Color = Vector4.One;

    /// <summary>The body's real radius in world units. Two bodies touch when they are nearer than their radii together.</summary>
    public double Radius = 0.05;

    /// <summary>How brightly a star shines, in units of the Sun. Planets are lit by it, 0 for what doesn't shine.</summary>
    public double Luminosity;

    /// <summary>Where the body was before the last step, for catching two that passed through each other inside it.</summary>
    internal double PrevX, PrevY;

    /// <summary>Set by the system once the body has left the others for good, unbound and on its way out.</summary>
    public bool Escaped;

    /// <summary>The speed the body keeps at infinity once escaped, G = 1 units.</summary>
    public double EscapeSpeed;

    /// <summary>Whether the body gives off light of its own, a planet lit by somebody else doesn't.</summary>
    public bool Shines => Kind is BodyKind.Body or BodyKind.Star;

    /// <summary>The radius a body of no known size gets, from its mass. The cube root keeps heavy bodies from swallowing the screen.</summary>
    public static double DefaultRadius(double mass) => Math.Max(0.03, 0.05 * Math.Cbrt(Math.Max(mass, 0.0)));

    public Body Clone() => (Body)MemberwiseClone();
}
