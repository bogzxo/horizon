# Picture checks for the desktop sample runs (dot-sourced by verify-desktop.ps1).
# Reads PNG files the engine wrote (a real surface readback) and answers questions about them:
# is the frame blank, did a region change, is there content where a control should be.
# Windows PowerShell 5.1 compatible, ASCII only, C# 5.

if (-not ('HorizonPictureCheck' -as [type])) {
    Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;

public static class HorizonPictureCheck
{
    public class Shot
    {
        public int Width, Height;
        public byte[] Pixels; // BGRA, top row first
    }

    public static Shot Load(string path)
    {
        // Read through a memory copy so the file is not held open while the engine may still write the next one.
        byte[] bytes = File.ReadAllBytes(path);
        using (MemoryStream ms = new MemoryStream(bytes))
        using (Bitmap bmp = new Bitmap(ms))
        {
            Shot s = new Shot();
            s.Width = bmp.Width;
            s.Height = bmp.Height;
            Rectangle all = new Rectangle(0, 0, bmp.Width, bmp.Height);
            BitmapData data = bmp.LockBits(all, ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
            try
            {
                int stride = data.Stride;
                s.Pixels = new byte[bmp.Width * bmp.Height * 4];
                for (int y = 0; y < bmp.Height; y++)
                    System.Runtime.InteropServices.Marshal.Copy(
                        new IntPtr(data.Scan0.ToInt64() + (long)y * stride), s.Pixels, y * bmp.Width * 4, bmp.Width * 4);
            }
            finally { bmp.UnlockBits(data); }
            return s;
        }
    }

    static void Clamp(Shot s, double fx, double fy, double fw, double fh, out int x0, out int y0, out int x1, out int y1)
    {
        x0 = Math.Max(0, (int)Math.Floor(fx * s.Width));
        y0 = Math.Max(0, (int)Math.Floor(fy * s.Height));
        x1 = Math.Min(s.Width, (int)Math.Ceiling((fx + fw) * s.Width));
        y1 = Math.Min(s.Height, (int)Math.Ceiling((fy + fh) * s.Height));
    }

    static double Luma(byte[] p, int i)
    {
        return 0.114 * p[i] + 0.587 * p[i + 1] + 0.299 * p[i + 2];
    }

    /// width, height, share of the most common colour, distinct colours (capped), mean luma, min alpha.
    public static double[] Stats(Shot s, double fx, double fy, double fw, double fh)
    {
        int x0, y0, x1, y1;
        Clamp(s, fx, fy, fw, fh, out x0, out y0, out x1, out y1);
        Dictionary<int, int> counts = new Dictionary<int, int>();
        long total = 0;
        double luma = 0;
        int minAlpha = 255;
        for (int y = y0; y < y1; y++)
            for (int x = x0; x < x1; x++)
            {
                int i = (y * s.Width + x) * 4;
                // Quantize to 5 bits a channel so anti-aliasing noise is one colour.
                int key = ((s.Pixels[i] >> 3) << 10) | ((s.Pixels[i + 1] >> 3) << 5) | (s.Pixels[i + 2] >> 3);
                int c;
                counts.TryGetValue(key, out c);
                counts[key] = c + 1;
                luma += Luma(s.Pixels, i);
                if (s.Pixels[i + 3] < minAlpha) minAlpha = s.Pixels[i + 3];
                total++;
            }
        int top = 0;
        foreach (int v in counts.Values) if (v > top) top = v;
        if (total == 0) return new double[] { s.Width, s.Height, 1, 0, 0, 0 };
        return new double[] { s.Width, s.Height, (double)top / total, counts.Count, luma / total, minAlpha };
    }

    /// Share of pixels in the region whose colour differs by more than `threshold` between two pictures
    /// of the same size, and the count. Different sizes count as everything changed.
    public static double[] Diff(Shot a, Shot b, double fx, double fy, double fw, double fh, int threshold)
    {
        if (a.Width != b.Width || a.Height != b.Height) return new double[] { 1.0, (double)a.Width * a.Height };
        int x0, y0, x1, y1;
        Clamp(a, fx, fy, fw, fh, out x0, out y0, out x1, out y1);
        long changed = 0, total = 0;
        for (int y = y0; y < y1; y++)
            for (int x = x0; x < x1; x++)
            {
                int i = (y * a.Width + x) * 4;
                int d = Math.Abs(a.Pixels[i] - b.Pixels[i]) + Math.Abs(a.Pixels[i + 1] - b.Pixels[i + 1]) + Math.Abs(a.Pixels[i + 2] - b.Pixels[i + 2]);
                if (d > threshold) changed++;
                total++;
            }
        if (total == 0) return new double[] { 0, 0 };
        return new double[] { (double)changed / total, changed };
    }

    /// Strong luma steps along rows in the region: a count that is near zero for a flat fill
    /// and large where text, borders or glyphs are drawn.
    public static long Edges(Shot s, double fx, double fy, double fw, double fh, int step)
    {
        int x0, y0, x1, y1;
        Clamp(s, fx, fy, fw, fh, out x0, out y0, out x1, out y1);
        long n = 0;
        for (int y = y0; y < y1; y++)
            for (int x = x0 + 1; x < x1; x++)
            {
                int i = (y * s.Width + x) * 4;
                if (Math.Abs(Luma(s.Pixels, i) - Luma(s.Pixels, i - 4)) > step) n++;
            }
        return n;
    }

    /// Height in pixels of the tallest run of rows holding strong steps, the smallest such run
    /// that still has them, and the number of runs: a rough read of text line heights in the region.
    /// Returns minRun, maxRun, runs.
    /// Every run of rows holding strong steps, as its height: the line heights of whatever is drawn in the region.
    public static int[] RunHeights(Shot s, double fx, double fy, double fw, double fh, int step, int minEdgesInRow)
    {
        int x0, y0, x1, y1;
        Clamp(s, fx, fy, fw, fh, out x0, out y0, out x1, out y1);
        List<int> heights = new List<int>();
        int run = 0;
        for (int y = y0; y <= y1; y++)
        {
            int n = 0;
            if (y < y1)
                for (int x = x0 + 1; x < x1; x++)
                {
                    int i = (y * s.Width + x) * 4;
                    if (Math.Abs(Luma(s.Pixels, i) - Luma(s.Pixels, i - 4)) > step) n++;
                }
            if (y < y1 && n >= minEdgesInRow) run++;
            else { if (run > 0) heights.Add(run); run = 0; }
        }
        return heights.ToArray();
    }

    public static int[] TextRuns(Shot s, double fx, double fy, double fw, double fh, int step, int minEdgesInRow)
    {
        int x0, y0, x1, y1;
        Clamp(s, fx, fy, fw, fh, out x0, out y0, out x1, out y1);
        int min = int.MaxValue, max = 0, runs = 0, run = 0;
        for (int y = y0; y <= y1; y++)
        {
            int n = 0;
            if (y < y1)
                for (int x = x0 + 1; x < x1; x++)
                {
                    int i = (y * s.Width + x) * 4;
                    if (Math.Abs(Luma(s.Pixels, i) - Luma(s.Pixels, i - 4)) > step) n++;
                }
            if (y < y1 && n >= minEdgesInRow) run++;
            else
            {
                if (run > 0) { runs++; if (run < min) min = run; if (run > max) max = run; }
                run = 0;
            }
        }
        if (runs == 0) min = 0;
        return new int[] { min, max, runs };
    }
}
'@
}

function Read-Shot {
    param([string]$Path)
    return [HorizonPictureCheck]::Load($Path)
}

function Get-ShotStats {
    # Whole-picture or region stats. Region is fractions x,y,w,h of the picture.
    param($Shot, [double[]]$Region = @(0, 0, 1, 1))
    $r = [HorizonPictureCheck]::Stats($Shot, $Region[0], $Region[1], $Region[2], $Region[3])
    return [pscustomobject]@{
        Width = [int]$r[0]; Height = [int]$r[1]; TopColorShare = $r[2]
        DistinctColors = [int]$r[3]; MeanLuma = $r[4]; MinAlpha = [int]$r[5]
    }
}

function Get-ShotDiff {
    param($A, $B, [double[]]$Region = @(0, 0, 1, 1), [int]$Threshold = 24)
    $r = [HorizonPictureCheck]::Diff($A, $B, $Region[0], $Region[1], $Region[2], $Region[3], $Threshold)
    return [pscustomobject]@{ Share = $r[0]; Pixels = [long]$r[1] }
}

function Get-ShotEdges {
    param($Shot, [double[]]$Region = @(0, 0, 1, 1), [int]$Step = 40)
    return [HorizonPictureCheck]::Edges($Shot, $Region[0], $Region[1], $Region[2], $Region[3], $Step)
}

function Get-ShotTextRuns {
    param($Shot, [double[]]$Region = @(0, 0, 1, 1), [int]$Step = 40, [int]$MinEdges = 2)
    $r = [HorizonPictureCheck]::TextRuns($Shot, $Region[0], $Region[1], $Region[2], $Region[3], $Step, $MinEdges)
    return [pscustomobject]@{ MinRun = $r[0]; MaxRun = $r[1]; Runs = $r[2] }
}

function Test-ShotLooksDrawn {
    # A real, drawn frame: opaque, more than a flat fill, and some structure. Returns the reasons it is not.
    param($Shot)
    $problems = @()
    $s = Get-ShotStats $Shot
    if ($s.MinAlpha -lt 255) { $problems += "transparent pixels (min alpha $($s.MinAlpha))" }
    if ($s.TopColorShare -gt 0.985) { $problems += ("one colour fills {0:P1} of the frame" -f $s.TopColorShare) }
    if ($s.DistinctColors -lt 12) { $problems += "only $($s.DistinctColors) distinct colours" }
    if ((Get-ShotEdges $Shot) -lt 400) { $problems += 'almost no edges: no text or borders drawn' }
    return $problems
}

function Get-ShotTextSummary {
    # How tall the lines of text in a picture are: the count of lines, the shortest, the median, and how many
    # are under 9 px (too small to read). Lines are found column by column band, so side-by-side texts count once each.
    param($Shot, [int]$Bands = 8, [int]$Step = 40, [int]$MinEdges = 2)
    $all = New-Object System.Collections.Generic.List[int]
    for ($b = 0; $b -lt $Bands; $b++) {
        $fx = $b / $Bands
        foreach ($h in [HorizonPictureCheck]::RunHeights($Shot, $fx, 0, 1.0 / $Bands, 1, $Step, $MinEdges)) {
            if ($h -ge 3) { $all.Add($h) }
        }
    }
    $sorted = @($all | Sort-Object)
    if ($sorted.Count -eq 0) { return [pscustomobject]@{ Lines = 0; Shortest = 0; Median = 0; Under9 = 0 } }
    return [pscustomobject]@{
        Lines = $sorted.Count; Shortest = $sorted[0]; Median = $sorted[[int]($sorted.Count / 2)]
        Under9 = @($sorted | Where-Object { $_ -lt 9 }).Count
    }
}

function Save-SideBySide {
    # The C# capture on the left and the Rust readback on the right, one PNG, for looking at both at once.
    param([string]$Left, [string]$Right, [string]$Path)
    Add-Type -AssemblyName System.Drawing
    $a = [System.Drawing.Image]::FromStream([IO.MemoryStream]::new([IO.File]::ReadAllBytes($Left)))
    $b = [System.Drawing.Image]::FromStream([IO.MemoryStream]::new([IO.File]::ReadAllBytes($Right)))
    try {
        $w = $a.Width + $b.Width + 8
        $h = [Math]::Max($a.Height, $b.Height)
        $bmp = New-Object System.Drawing.Bitmap($w, $h)
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        try {
            $g.Clear([System.Drawing.Color]::FromArgb(255, 255, 0, 255))
            $g.DrawImage($a, 0, 0, $a.Width, $a.Height)
            $g.DrawImage($b, $a.Width + 8, 0, $b.Width, $b.Height)
        } finally { $g.Dispose() }
        $bmp.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
        $bmp.Dispose()
    } finally { $a.Dispose(); $b.Dispose() }
}
