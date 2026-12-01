namespace ThreeBody.Simulation;

/// <summary>
/// Where every body has been. The simulation writes a row whenever the bodies have moved on by a small part of their
/// shortest orbit, inside its own stepping, so a path is as smooth at 128x as at 1x and tight where the motion is
/// tight. Every body alive at a row is in it, which is what lets a trail be drawn as seen from another body or from a
/// turning frame: where both were at the same moment is known. Rows are numbered from the start and the oldest are
/// written over. Simulation thread only.
/// </summary>
public sealed class History
{
    /// <summary>How many rows are kept.</summary>
    public const int Capacity = 1 << 14;

    /// <summary>The path of one body, part of the rows of the history from the one it first appeared in.</summary>
    public sealed class Track
    {
        internal readonly double[] X = new double[Capacity], Y = new double[Capacity];

        /// <summary>The number of the first row the body is in.</summary>
        public long First { get; internal set; }
    }

    private readonly Dictionary<Body, Track> tracks = new();
    private readonly List<Body> gone = new();
    private readonly double[] times = new double[Capacity];

    /// <summary>How many rows were ever written, the newest is this less one.</summary>
    public long Total { get; private set; }

    /// <summary>The number of the oldest row still kept.</summary>
    public long Oldest => Math.Max(0, Total - Capacity);

    public void Clear()
    {
        tracks.Clear();
        Total = 0;
    }

    /// <summary>The track of a body, null for one that has no row yet.</summary>
    public Track? Of(Body body) => tracks.GetValueOrDefault(body);

    /// <summary>The oldest row of a track that can still be read.</summary>
    public long OldestOf(Track track) => Math.Max(track.First, Oldest);

    public double TimeAt(long row) => times[row & (Capacity - 1)];

    /// <summary>Where a body was at a row, which has to be one of its track that is still kept.</summary>
    public static (double X, double Y) At(Track track, long row)
    {
        int slot = (int)(row & (Capacity - 1));
        return (track.X[slot], track.Y[slot]);
    }

    /// <summary>Writes a row with where every body is now. Bodies that are no longer there lose their track.</summary>
    public void Record(double time, IReadOnlyList<Body> bodies)
    {
        if (tracks.Count > bodies.Count || tracks.Count > 0 && bodies.Count == 0) Prune(bodies);

        int slot = (int)(Total & (Capacity - 1));
        times[slot] = time;
        for (int i = 0; i < bodies.Count; i++)
        {
            var body = bodies[i];
            if (!tracks.TryGetValue(body, out var track))
            {
                if (tracks.Count >= bodies.Count) Prune(bodies);
                tracks[body] = track = new Track { First = Total };
            }
            track.X[slot] = body.X;
            track.Y[slot] = body.Y;
        }
        Total++;
    }

    private void Prune(IReadOnlyList<Body> bodies)
    {
        gone.Clear();
        foreach (var body in tracks.Keys)
        {
            bool alive = false;
            for (int i = 0; i < bodies.Count && !alive; i++) alive = ReferenceEquals(bodies[i], body);
            if (!alive) gone.Add(body);
        }
        foreach (var body in gone) tracks.Remove(body);
    }
}
