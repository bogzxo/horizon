namespace Horizon.Platform;

/// <summary>
/// How the system's own frame is drawn around a window whose title bar the program draws itself: on Windows 11 the
/// thin border, its colour, and whether the system's parts of the frame (the shadow's tint, the caption buttons' menus)
/// are dark. A Mac draws nothing of the kind and ignores it.
/// </summary>
/// <param name="Dark">Whether the frame follows a dark look.</param>
/// <param name="Border">The border's colour in sRGB (0..1 per channel), null for the system's own.</param>
public readonly record struct PlatformFrameAppearance(bool Dark, (float R, float G, float B)? Border);
