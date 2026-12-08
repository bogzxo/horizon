using Horizon.UI.Skinning;

namespace Horizon.UI;

public partial class UICompositor
{
    private sealed record PaletteSkinRequest(string Directory, string File, Action<UIPalette> Apply);
    private PaletteSkinRequest? requestedPaletteSkin, loadedPaletteRequest;
    private readonly List<UISkin> paletteSkins = [];
    private UISkin? paletteSkin;

    /// <summary>Requests a private skin with a custom palette. A null palette restores normal theme loading.</summary>
    public void SetPaletteSkin(string directory, string file, Action<UIPalette>? apply)
    {
        lock (skinLock)
            requestedPaletteSkin = apply is null ? null : new(directory, file, apply);

        if (Horizon.Engine.GameEngine.Instance?.WindowManager is { } window)
        {
            window.RequestFrames();
            window.Wake();
        }
    }

    private partial bool LoadRequestedPaletteSkin();

    private partial bool LoadRequestedPaletteSkin()
    {
        PaletteSkinRequest? request;
        lock (skinLock)
            request = requestedPaletteSkin;

        if (request is null)
        {
            // The caller re-requests its normal theme when clearing the palette.
            loadedPaletteRequest = null;
            return false;
        }

        if (ReferenceEquals(loadedPaletteRequest, request))
        {
            if (paletteSkin is null)
                return false;
            UsePaletteSkin(request, paletteSkin);
            return true;
        }

        loadedPaletteRequest = request;
        paletteSkin = null;
        if (UISkin.Load(request.Directory, request.File) is not { } loaded)
            return false;

        request.Apply(loaded.Palette);
        paletteSkins.Add(loaded);
        paletteSkin = loaded;
        UsePaletteSkin(request, loaded);
        return true;
    }

    private void UsePaletteSkin(PaletteSkinRequest request, UISkin loaded)
    {
        lock (skinLock)
        {
            if (ReferenceEquals(requestedPaletteSkin, request))
                requestedSkin = null;
        }

        if (ReferenceEquals(Skin, loaded))
            return;
        Skin = loaded;
        pictureCurrent = false;
        refreshedAt = 0;
        if (Horizon.Engine.GameEngine.Instance?.WindowManager is { } window)
        {
            window.RequestFrames();
            window.Wake();
        }
    }

    /// <summary>Releases private palette skins on the render thread when the scene is disposed.</summary>
    public void DisposePaletteSkins()
    {
        foreach (UISkin skin in paletteSkins)
            skin.Dispose();
        paletteSkins.Clear();
    }
}
