using Horizon.UI.Components;

namespace Horizon.Tests;

public class UITextGraphemeTests
{
    public static TheoryData<string, int> Clusters => new()
    {
        { "🙂", 2 }, { "👍🏽", 4 }, { "👨‍👩‍👧", 8 }, { "🇬🇧", 4 }, { "e\u0301", 2 }
    };

    [Theory]
    [MemberData(nameof(Clusters))]
    public void Left_right_and_shift_stop_only_at_cluster_boundaries(string cluster, int units)
    {
        var doc = new UITextDocument { Text = $"a{cluster} z" };
        doc.MoveTo(new(0, 1));
        doc.MoveHorizontally(1, selecting: true);
        Assert.Equal(cluster, doc.SelectedText);
        Assert.Equal(new UITextPosition(0, 1 + units), doc.Caret);
        Assert.Equal(2, doc.GraphemeColumn(doc.Caret));

        doc.MoveHorizontally(-1, selecting: true);
        Assert.False(doc.HasSelection);
        Assert.Equal(new UITextPosition(0, 1), doc.Caret);
        doc.MoveTo(new(0, units));
        Assert.Equal(new UITextPosition(0, 1), doc.Caret);
        doc.MoveHorizontally(1, selecting: false);
        doc.MoveHorizontally(-1, selecting: false);
        Assert.Equal(new UITextPosition(0, 1), doc.Caret);
    }

    [Theory]
    [MemberData(nameof(Clusters))]
    public void Delete_and_backspace_remove_whole_clusters_and_undo_restores_them(string cluster, int units)
    {
        string original = $"a{cluster}z";
        var doc = new UITextDocument { Text = original };
        doc.MoveTo(new(0, 1));
        doc.Delete();
        Assert.Equal("az", doc.Text);
        Assert.Equal(new UITextPosition(0, 1), doc.Caret);
        doc.Undo();
        Assert.Equal(original, doc.Text);

        doc.MoveTo(new(0, 1 + units));
        doc.Backspace();
        Assert.Equal("az", doc.Text);
        Assert.Equal(new UITextPosition(0, 1), doc.Caret);
        doc.Undo();
        Assert.Equal(original, doc.Text);
        Assert.Equal(new UITextPosition(0, 1 + units), doc.Caret);
    }

    [Theory]
    [MemberData(nameof(Clusters))]
    public void Word_selection_expands_to_the_whole_cluster(string cluster, int units)
    {
        var doc = new UITextDocument { Text = $"a {cluster} z" };
        doc.SelectWordAt(new(0, units + 1));
        Assert.Equal(cluster, doc.SelectedText);
        Assert.Equal(new UITextPosition(0, 2), doc.SelectionStart);
        Assert.Equal(new UITextPosition(0, 2 + units), doc.SelectionEnd);
    }

    [Fact]
    public void Combining_marks_are_part_of_the_word_and_adjacent_emoji_select_individually()
    {
        var doc = new UITextDocument { Text = "cafe\u0301 🙂👍🏽" };
        doc.SelectWordAt(new(0, 4));
        Assert.Equal("cafe\u0301", doc.SelectedText);
        doc.SelectWordAt(new(0, 7));
        Assert.Equal("🙂", doc.SelectedText);
    }

    [Fact]
    public void Joining_lines_and_external_edits_snap_carets_after_clusters_change()
    {
        var doc = new UITextDocument { Text = "🇬\n🇧z" };
        doc.MoveTo(new(1, 0));
        doc.Backspace();
        Assert.Equal("🇬🇧z", doc.Text);
        Assert.Equal(default, doc.Caret);

        doc.MoveTo(new(0, 4));
        doc.ApplyExternal("e\u0301z", (_, _, _) => null, _ => new UITextPosition(0, 1));
        Assert.Equal(default, doc.Caret);
    }

    [Fact]
    public void Vertical_moves_and_box_selections_preserve_valid_carets()
    {
        var doc = new UITextDocument { Text = "abz\na👍🏽z" };
        doc.MoveTo(new(0, 2));
        doc.MoveVertically(1, selecting: false);
        Assert.Equal(new UITextPosition(1, 5), doc.Caret);
        doc.SelectColumn(new(0, 1), new(1, 3));
        Assert.Equal("👍🏽", doc.SelectedText);
        Assert.Single(doc.ExtraCarets);
        doc.Backspace();
        Assert.Equal("a\naz", doc.Text);
    }
}
