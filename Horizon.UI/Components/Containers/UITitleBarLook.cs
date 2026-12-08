using System.Numerics;

namespace Horizon.UI.Components;

/// <summary>Optional caption metrics, surface roles and text treatment for a custom top-level title bar.</summary>
/// <param name="Height">The bar height in window units.</param>
/// <param name="Buttons">The widths of minimize, maximize and close in that order, in window units.</param>
/// <param name="ButtonHeight">The height of the caption buttons in window units.</param>
/// <param name="EndInset">The room past the buttons while the window is restored.</param>
/// <param name="ButtonRole">The surface role for minimize and maximize.</param>
/// <param name="CloseRole">The surface role for close.</param>
/// <param name="Ink">The title's foreground colour.</param>
/// <param name="Halo">The reach of the soft halo around the title and caption glyphs, zero for none.</param>
public sealed record UITitleBarLook(float Height, Vector3 Buttons, float ButtonHeight, float EndInset,
    string ButtonRole, string CloseRole, Vector4 Ink, float Halo);
