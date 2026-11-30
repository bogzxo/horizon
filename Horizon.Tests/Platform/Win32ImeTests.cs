using System.Numerics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Engine;
using Horizon.Input;
using Horizon.Platform.Desktop;
using Horizon.Rendering.Spriting;
using Horizon.UI;
using Horizon.UI.Components;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.Tests.Platform;

[Collection("UI focus restoration")]
[SupportedOSPlatform("windows")]
public sealed unsafe class Win32ImeTests
{
    [Theory]
    [InlineData("にほん", "日本", 3)]
    [InlineData("nihao", "你好", 5)]
    [InlineData("한글", "한글", 2)]
    [InlineData("emoji", "🙂", 5)]
    public void A_sequence_marks_preedit_and_emits_one_whole_commit(string preedit, string result, int cursor)
    {
        Assert.True(Win32Ime.Decode(Win32.WM_IME_STARTCOMPOSITION, 0, null, null, 0, [],
            out var typed, out var composition));
        Assert.Null(typed);
        Assert.Null(composition);

        Assert.True(Win32Ime.Decode(Win32.WM_IME_COMPOSITION, Win32.GCS_COMPSTR, preedit, null, cursor, [],
            out typed, out composition));
        Assert.Null(typed);
        Assert.Equal(InputEventKind.Composition, composition?.Kind);
        Assert.Equal(preedit, composition?.Text);
        Assert.Equal(cursor, composition?.CompositionCursor);

        Assert.True(Win32Ime.Decode(Win32.WM_IME_COMPOSITION, Win32.GCS_RESULTSTR, null, result, 0, [],
            out typed, out composition));
        Assert.Equal(InputEventKind.Text, typed?.Kind);
        Assert.Equal(result, typed?.Text);
        Assert.Equal(string.Empty, composition?.Text);

        Assert.True(Win32Ime.Decode(Win32.WM_IME_ENDCOMPOSITION, 0, null, null, 0, [],
            out typed, out composition));
        Assert.Null(typed);
        Assert.Equal(string.Empty, composition?.Text);
    }

    [Fact]
    public void Conversion_selects_the_target_clause_and_cancellation_clears_it()
    {
        Assert.True(Win32Ime.Decode(Win32.WM_IME_COMPOSITION, Win32Ime.GcsCompAttr, "今日は", null, 3, [2, 1, 3, 1],
            out var typed, out var composition));
        Assert.Null(typed);
        Assert.Equal(1, composition?.CompositionCursor);
        Assert.Equal(2, composition?.CompositionLength);

        Assert.True(Win32Ime.Decode(Win32.WM_IME_COMPOSITION, 0, null, null, 0, [],
            out typed, out composition));
        Assert.Null(typed);
        Assert.Equal(string.Empty, composition?.Text);
    }

    [Fact]
    public void The_same_message_can_commit_one_clause_and_begin_the_next()
    {
        Assert.True(Win32Ime.Decode(Win32.WM_IME_COMPOSITION, Win32.GCS_RESULTSTR | Win32.GCS_COMPSTR,
            "か", "日本", 9, [], out var typed, out var composition));
        Assert.Equal("日本", typed?.Text);
        Assert.Equal("か", composition?.Text);
        Assert.Equal(1, composition?.CompositionCursor);
    }

    [Fact]
    public void Unavailable_imm_result_falls_back_to_the_default_window()
    {
        Assert.False(Win32Ime.Decode(Win32.WM_IME_COMPOSITION, Win32.GCS_RESULTSTR, null, null, 0, [],
            out var typed, out var composition));
        Assert.Null(typed);
        Assert.Null(composition);
        Assert.False(Win32Ime.Decode(Win32.WM_CHAR, 0, null, null, 0, [], out typed, out composition));
    }

    [Fact]
    public void Decoded_preedit_draws_an_underline_without_editing_the_document()
    {
        var skin = new UISkin(new UIFont(Path.Combine(AppContext.BaseDirectory, "Assets", "fonts", "cascadia_mono"), "cascadia_mono.ttf"))
        {
            HighlightColor = new Vector4(1, 0, 1, 1),
        };
        using var compositor = new UICompositor(new Camera2D(new Vector2(800, 600)));
        var module = compositor.CreateModule();
        var editor = module.AddComponent(new CodeEditor("let x = ") { Size = new Vector2(420, 240) });
        compositor.Focus = editor;
        module.Layout(UIRect.FromCenter(Vector2.Zero, new Vector2(800, 600)), skin);
        editor.Document.MoveToEnd(false);

        var draw = new UIDrawList();
        Assert.False(DrawHasUnderline());
        Win32Ime.Decode(Win32.WM_IME_COMPOSITION, Win32.GCS_COMPSTR, "nihao", null, 5, [],
            out _, out var composition);
        var update = Assert.IsType<InputEvent>(composition);
        editor.OnComposition(update.Text ?? string.Empty, update.CompositionCursor, update.CompositionLength);
        Assert.True(DrawHasUnderline());
        Assert.Equal("let x = ", editor.Text);

        bool DrawHasUnderline()
        {
            draw.Begin(skin, 1, 1.0f / 60.0f, 1.0f / 60.0f);
            module.Paint(draw);
            draw.End();

            uint highlight = SpriteItem.PackColor(skin.HighlightColor);
            foreach (ref readonly var item in draw.Items)
                if (item.Color == highlight && item.AxisX.Length() > 4 && Math.Abs(item.AxisY.Length() - 1.5f) < 0.01f)
                    return true;
            return false;
        }
    }

    [Theory]
    [InlineData(0x0041u, "A")]
    [InlineData(0x3042u, "あ")]
    [InlineData(0x1F600u, "😀")]
    [InlineData(0x10FFFFu, "\U0010FFFF")]
    [InlineData(0xD800u, null)]
    [InlineData(0x110000u, null)]
    public void Glfw_codepoints_become_whole_utf16_strings(uint scalar, string? expected) =>
        Assert.Equal(expected, GlfwKeyboard.ScalarText(scalar));

    [Fact]
    public void Candidate_rectangle_keeps_a_nonempty_caret_inside_the_client()
    {
        var client = new Win32.RECT { Right = 640, Bottom = 480 };
        var rect = Win32Ime.CandidateRect(client, 31, 101, 3, 19);
        Assert.Equal((31, 101, 3, 19), (rect.Left, rect.Top, rect.Width, rect.Height));

        rect = Win32Ime.CandidateRect(client, -4, 479, int.MaxValue, 0);
        Assert.Equal((0, 479, 640, 1), (rect.Left, rect.Top, rect.Width, rect.Height));
    }

    [Fact]
    public void InputPane_uses_the_inspectable_slots_and_one_byte_booleans()
    {
        nint* methods = stackalloc nint[8];
        methods[6] = (nint)(delegate* unmanaged[Stdcall]<nint, nint, Guid*, nint*, int>)&GetPane;
        nint* instance = &methods[0];
        Assert.Equal(Win32.S_OK, Win32TouchKeyboard.GetForWindow((nint)(&instance), 42,
            new Guid("8A6B3F26-7090-4793-944C-C3F2CDE26276"), out nint pane));
        Assert.Equal((nint)42, pane);

        methods[6] = (nint)(delegate* unmanaged[Stdcall]<nint, byte*, int>)&Show;
        methods[7] = (nint)(delegate* unmanaged[Stdcall]<nint, byte*, int>)&Hide;
        Assert.Equal(Win32.S_OK, Win32TouchKeyboard.CallTrySetActive((nint)(&instance), true, out bool shown));
        Assert.True(shown);
        Assert.Equal(Win32.S_FALSE, Win32TouchKeyboard.CallTrySetActive((nint)(&instance), false, out bool hidden));
        Assert.False(hidden);
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static int GetPane(nint self, nint window, Guid* iid, nint* pane)
    {
        if (*iid != new Guid("8A6B3F26-7090-4793-944C-C3F2CDE26276"))
            return Win32.E_NOINTERFACE;
        *pane = window;
        return Win32.S_OK;
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static int Show(nint self, byte* value)
    {
        *value = 1;
        return Win32.S_OK;
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static int Hide(nint self, byte* value)
    {
        *value = 0;
        return Win32.S_FALSE;
    }
}
