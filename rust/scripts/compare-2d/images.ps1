# Image comparison for scripts/compare-2d.ps1, dot-sourced by it. Nothing runs at load: functions and constants only.
# ASCII only (Windows PowerShell 5.1 reads a BOM-less file in the ANSI code page).
#
# Two pictures are compared only when they have the same width and height. Nothing is scaled, cropped or aligned.
# The numbers describe the difference; no value here is a pass or fail threshold, and none may be read as one.
# Regions (a tile grid and optional ignore rectangles) exist so a person can open the side-by-side picture at the
# listed place. Pixel difference is taken over B, G and R; alpha is ignored.
#
# The native part is C# 5 on purpose: Windows PowerShell 5.1 compiles Add-Type with the .NET Framework compiler.

$script:ImageDiffReady = $false
$script:ImageDiffError = ''

$script:ImageDiffSource = @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Drawing.Drawing2D;
using System.Runtime.InteropServices;

public sealed class HorizonImageDiffResult
{
    public string Error;
    public int WidthA, HeightA, WidthB, HeightB;
    public long Counted, Differing;
    public double MeanAbs, MeanB, MeanG, MeanR, Rmse;
    public int MaxDelta;
    public double? Psnr;
    public long[] Hist;
    public int BoxX, BoxY, BoxW, BoxH;
    public int TilesX, TilesY;
    public long[] TileCounted, TileDiffering;
    public double[] TileMeanAbs;
}

public static class HorizonImageDiff2D
{
    static byte[] ReadPixels(Bitmap bmp, out int stride)
    {
        Rectangle rect = new Rectangle(0, 0, bmp.Width, bmp.Height);
        BitmapData data = bmp.LockBits(rect, ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
        try
        {
            stride = Math.Abs(data.Stride);
            byte[] buf = new byte[stride * bmp.Height];
            Marshal.Copy(data.Scan0, buf, 0, buf.Length);
            return buf;
        }
        finally { bmp.UnlockBits(data); }
    }

    // ignore: x, y, width, height quadruples. diffPath and pairPath may be empty to skip the pictures.
    public static HorizonImageDiffResult Compare(string pathA, string pathB, int tilesX, int tilesY, int[] ignore, int amplify, string diffPath, string pairPath)
    {
        HorizonImageDiffResult res = new HorizonImageDiffResult();
        using (Bitmap a = new Bitmap(pathA))
        using (Bitmap b = new Bitmap(pathB))
        {
            res.WidthA = a.Width; res.HeightA = a.Height; res.WidthB = b.Width; res.HeightB = b.Height;
            if (a.Width != b.Width || a.Height != b.Height) { res.Error = "sizes differ"; return res; }
            int w = a.Width, h = a.Height, strideA, strideB;
            byte[] pa = ReadPixels(a, out strideA);
            byte[] pb = ReadPixels(b, out strideB);

            bool[] skip = new bool[w * h];
            if (ignore != null)
            {
                for (int i = 0; i + 3 < ignore.Length; i += 4)
                {
                    int x0 = Math.Max(0, ignore[i]), y0 = Math.Max(0, ignore[i + 1]);
                    int x1 = Math.Min(w, ignore[i] + ignore[i + 2]), y1 = Math.Min(h, ignore[i + 1] + ignore[i + 3]);
                    for (int y = y0; y < y1; y++) { for (int x = x0; x < x1; x++) { skip[y * w + x] = true; } }
                }
            }

            int tileCount = tilesX * tilesY;
            long[] tileCounted = new long[tileCount];
            long[] tileDiffering = new long[tileCount];
            double[] tileSum = new double[tileCount];
            long[] hist = new long[5];
            byte[] diff = new byte[w * h * 4];
            long counted = 0, differing = 0;
            double sumAbs = 0, sumSq = 0, sumB = 0, sumG = 0, sumR = 0;
            int maxDelta = 0, minX = w, minY = h, maxX = -1, maxY = -1;

            for (int y = 0; y < h; y++)
            {
                int ty = (int)((long)y * tilesY / h);
                for (int x = 0; x < w; x++)
                {
                    int di = (y * w + x) * 4;
                    if (skip[y * w + x])
                    {
                        diff[di] = 96; diff[di + 1] = 0; diff[di + 2] = 96; diff[di + 3] = 255;
                        continue;
                    }
                    int ia = y * strideA + x * 4, ib = y * strideB + x * 4;
                    int db = Math.Abs(pa[ia] - pb[ib]);
                    int dg = Math.Abs(pa[ia + 1] - pb[ib + 1]);
                    int dr = Math.Abs(pa[ia + 2] - pb[ib + 2]);
                    int m = Math.Max(db, Math.Max(dg, dr));
                    int tile = ty * tilesX + (int)((long)x * tilesX / w);
                    counted++;
                    tileCounted[tile]++;
                    sumB += db; sumG += dg; sumR += dr;
                    sumAbs += db + dg + dr;
                    sumSq += (double)db * db + (double)dg * dg + (double)dr * dr;
                    tileSum[tile] += (db + dg + dr) / 3.0;
                    if (m > maxDelta) maxDelta = m;
                    if (m == 0) { hist[0]++; }
                    else
                    {
                        differing++;
                        tileDiffering[tile]++;
                        hist[m <= 4 ? 1 : (m <= 16 ? 2 : (m <= 64 ? 3 : 4))]++;
                        if (x < minX) minX = x;
                        if (x > maxX) maxX = x;
                        if (y < minY) minY = y;
                        if (y > maxY) maxY = y;
                    }
                    diff[di] = (byte)Math.Min(255, db * amplify);
                    diff[di + 1] = (byte)Math.Min(255, dg * amplify);
                    diff[di + 2] = (byte)Math.Min(255, dr * amplify);
                    diff[di + 3] = 255;
                }
            }

            res.Counted = counted; res.Differing = differing; res.MaxDelta = maxDelta; res.Hist = hist;
            res.TilesX = tilesX; res.TilesY = tilesY; res.TileCounted = tileCounted; res.TileDiffering = tileDiffering;
            res.TileMeanAbs = new double[tileCount];
            for (int t = 0; t < tileCount; t++) { res.TileMeanAbs[t] = tileCounted[t] > 0 ? tileSum[t] / tileCounted[t] : 0.0; }
            if (counted > 0)
            {
                res.MeanAbs = sumAbs / (counted * 3.0);
                res.MeanB = sumB / counted; res.MeanG = sumG / counted; res.MeanR = sumR / counted;
                res.Rmse = Math.Sqrt(sumSq / (counted * 3.0));
                res.Psnr = res.Rmse > 0 ? (double?)(20.0 * Math.Log10(255.0 / res.Rmse)) : null;
            }
            if (maxX >= 0) { res.BoxX = minX; res.BoxY = minY; res.BoxW = maxX - minX + 1; res.BoxH = maxY - minY + 1; }

            if (!string.IsNullOrEmpty(diffPath) || !string.IsNullOrEmpty(pairPath))
            {
                using (Bitmap d = new Bitmap(w, h, PixelFormat.Format32bppArgb))
                {
                    BitmapData bd = d.LockBits(new Rectangle(0, 0, w, h), ImageLockMode.WriteOnly, PixelFormat.Format32bppArgb);
                    try
                    {
                        for (int y = 0; y < h; y++)
                        {
                            Marshal.Copy(diff, y * w * 4, new IntPtr(bd.Scan0.ToInt64() + (long)y * bd.Stride), w * 4);
                        }
                    }
                    finally { d.UnlockBits(bd); }
                    if (!string.IsNullOrEmpty(diffPath)) { d.Save(diffPath, ImageFormat.Png); }
                    if (!string.IsNullOrEmpty(pairPath))
                    {
                        using (Bitmap p = new Bitmap(w * 3 + 16, h, PixelFormat.Format32bppArgb))
                        using (Graphics g = Graphics.FromImage(p))
                        {
                            g.Clear(Color.FromArgb(255, 32, 32, 32));
                            g.InterpolationMode = InterpolationMode.NearestNeighbor;
                            g.DrawImage(a, new Rectangle(0, 0, w, h), 0, 0, w, h, GraphicsUnit.Pixel);
                            g.DrawImage(b, new Rectangle(w + 8, 0, w, h), 0, 0, w, h, GraphicsUnit.Pixel);
                            g.DrawImage(d, new Rectangle(2 * w + 16, 0, w, h), 0, 0, w, h, GraphicsUnit.Pixel);
                            p.Save(pairPath, ImageFormat.Png);
                        }
                    }
                }
            }
        }
        return res;
    }
}
'@

function Initialize-ImageDiff {
    if ($script:ImageDiffReady) { return $true }
    if ('HorizonImageDiff2D' -as [type]) { $script:ImageDiffReady = $true; return $true }
    try { Add-Type -AssemblyName System.Drawing -ErrorAction SilentlyContinue } catch { }
    foreach ($asm in @('System.Drawing', 'System.Drawing.Common')) {
        try {
            Add-Type -TypeDefinition $script:ImageDiffSource -Language CSharp -ReferencedAssemblies $asm -ErrorAction Stop
            $script:ImageDiffReady = $true
            return $true
        } catch { $script:ImageDiffError = "the image comparison code did not compile or load: $($_.Exception.Message)" }
    }
    return $false
}

# Turns -DiffIgnore values ("x,y,w,h") into a flat int[] and says what was wrong when one does not parse.
function ConvertTo-IgnoreRects([string[]]$Specs) {
    $flat = New-Object System.Collections.Generic.List[int]
    foreach ($s in @($Specs)) {
        if (-not $s) { continue }
        $m = [regex]::Match($s, '^\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*$')
        if (-not $m.Success) { return $null }
        foreach ($g in 1..4) { $flat.Add([int]$m.Groups[$g].Value) }
    }
    return [int[]]$flat.ToArray()
}

# Compares two same-size pictures. Always returns an object; when the pictures cannot be compared it says why in
# `reason` and leaves the metrics empty. Never scales anything.
function Compare-ImagePair([string]$PathA, [string]$PathB, [string]$OutDir, [string]$Label, [int]$TilesX, [int]$TilesY, [int[]]$Ignore, [int]$Amplify) {
    $o = [ordered]@{
        label = $Label; imageA = $PathA; imageB = $PathB; compared = $false; reason = $null
        widthA = $null; heightA = $null; widthB = $null; heightB = $null; byteIdentical = $null
        pixelsCounted = $null; pixelsDiffering = $null; differingPercent = $null
        meanAbsDelta = $null; meanAbsDeltaB = $null; meanAbsDeltaG = $null; meanAbsDeltaR = $null; rmse = $null; psnrDb = $null; maxDelta = $null
        histogram = $null; differingBox = $null; ignored = @(); tiles = @(); mostDifferentTiles = @(); diffPng = $null; sideBySidePng = $null
        scope = 'B, G, R channels 0..255 over pixels outside the ignored rectangles; alpha ignored; no scaling, cropping or alignment'
    }
    if (-not (Test-Path -LiteralPath $PathA) -or -not (Test-Path -LiteralPath $PathB)) { $o.reason = 'a picture is missing'; return [pscustomobject]$o }
    if (-not (Initialize-ImageDiff)) { $o.reason = $script:ImageDiffError; return [pscustomobject]$o }
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
    $diffPath = Join-Path $OutDir "$Label-diff.png"
    $pairPath = Join-Path $OutDir "$Label-side-by-side.png"
    try {
        $o.byteIdentical = ((Get-FileHash -LiteralPath $PathA -Algorithm SHA256).Hash -eq (Get-FileHash -LiteralPath $PathB -Algorithm SHA256).Hash)
        $r = [HorizonImageDiff2D]::Compare($PathA, $PathB, $TilesX, $TilesY, $Ignore, $Amplify, $diffPath, $pairPath)
    } catch { $o.reason = "comparison failed: $($_.Exception.Message)"; return [pscustomobject]$o }
    $o.widthA = $r.WidthA; $o.heightA = $r.HeightA; $o.widthB = $r.WidthB; $o.heightB = $r.HeightB
    if ($r.Error) { $o.reason = "$($r.Error): $($r.WidthA)x$($r.HeightA) against $($r.WidthB)x$($r.HeightB); no scaling is done, so no regions are compared"; return [pscustomobject]$o }
    $o.compared = $true
    $o.pixelsCounted = $r.Counted; $o.pixelsDiffering = $r.Differing
    $o.differingPercent = $(if ($r.Counted -gt 0) { [math]::Round(100.0 * $r.Differing / $r.Counted, 3) } else { $null })
    $o.meanAbsDelta = [math]::Round($r.MeanAbs, 4); $o.meanAbsDeltaB = [math]::Round($r.MeanB, 4); $o.meanAbsDeltaG = [math]::Round($r.MeanG, 4); $o.meanAbsDeltaR = [math]::Round($r.MeanR, 4)
    $o.rmse = [math]::Round($r.Rmse, 4)
    $o.psnrDb = $(if ($null -ne $r.Psnr) { [math]::Round([double]$r.Psnr, 2) } else { $null })
    $o.maxDelta = $r.MaxDelta
    $o.histogram = [ordered]@{ 'delta0' = $r.Hist[0]; 'delta1to4' = $r.Hist[1]; 'delta5to16' = $r.Hist[2]; 'delta17to64' = $r.Hist[3]; 'delta65to255' = $r.Hist[4]
        note = 'pixels by their largest channel difference; the bin edges describe, they are not thresholds' }
    $o.differingBox = $(if ($r.BoxW -gt 0) { "$($r.BoxX),$($r.BoxY),$($r.BoxW),$($r.BoxH)" } else { $null })
    $o.ignored = @(ConvertTo-RectStrings $Ignore)
    $w = $r.WidthA; $h = $r.HeightA
    $tiles = @()
    for ($ty = 0; $ty -lt $TilesY; $ty++) {
        for ($tx = 0; $tx -lt $TilesX; $tx++) {
            $i = $ty * $TilesX + $tx
            $x0 = [int][math]::Ceiling($tx * $w / $TilesX); $x1 = [int][math]::Ceiling(($tx + 1) * $w / $TilesX)
            $y0 = [int][math]::Ceiling($ty * $h / $TilesY); $y1 = [int][math]::Ceiling(($ty + 1) * $h / $TilesY)
            $c = $r.TileCounted[$i]
            $tiles += [pscustomobject][ordered]@{
                tile = "$tx,$ty"; rect = "$x0,$y0,$($x1 - $x0),$($y1 - $y0)"; pixelsCounted = $c
                meanAbsDelta = [math]::Round($r.TileMeanAbs[$i], 4)
                differingPercent = $(if ($c -gt 0) { [math]::Round(100.0 * $r.TileDiffering[$i] / $c, 3) } else { $null }) }
        }
    }
    $o.tiles = $tiles
    $o.mostDifferentTiles = @($tiles | Where-Object { $_.pixelsCounted -gt 0 } | Sort-Object -Property meanAbsDelta -Descending | Select-Object -First 5)
    $o.diffPng = $diffPath; $o.sideBySidePng = $pairPath
    return [pscustomobject]$o
}

function ConvertTo-RectStrings([int[]]$Flat) {
    $out = @()
    for ($i = 0; $i + 3 -lt @($Flat).Count; $i += 4) { $out += ('{0},{1},{2},{3}' -f $Flat[$i], $Flat[$i + 1], $Flat[$i + 2], $Flat[$i + 3]) }
    return $out
}
