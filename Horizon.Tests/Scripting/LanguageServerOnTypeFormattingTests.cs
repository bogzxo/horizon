using System.IO.Pipes;
using System.Text.Json.Nodes;

using Horizon.UI.Components;
using Horizon.UI.Scripting;

namespace Horizon.Tests.Scripting;

public partial class LanguageServerTests
{
    [Fact]
    public async Task OnTypeFormattingUsesOnlyAdvertisedTriggersAndCurrentUtf16Position()
    {
        using var toServer = new AnonymousPipeServerStream(PipeDirection.Out);
        using var serverIn = new AnonymousPipeClientStream(PipeDirection.In, toServer.ClientSafePipeHandle);
        using var fromServer = new AnonymousPipeServerStream(PipeDirection.Out);
        using var clientIn = new AnonymousPipeClientStream(PipeDirection.In, fromServer.ClientSafePipeHandle);
        using var server = LanguageServer.Over("typing", "csharp", Path.GetTempPath(), clientIn, toServer);
        var initialize = ReadMessage(serverIn);
        Assert.False(initialize["params"]!["capabilities"]!["textDocument"]!["onTypeFormatting"]!["dynamicRegistration"]!.GetValue<bool>());
        Write(fromServer, new JsonObject { ["id"] = initialize["id"]!.DeepClone(), ["result"] = new JsonObject { ["capabilities"] = new JsonObject
        {
            ["documentOnTypeFormattingProvider"] = new JsonObject { ["firstTriggerCharacter"] = ";", ["moreTriggerCharacter"] = new JsonArray("}", "\n") }
        } } }.ToJsonString());
        ReadMessage(serverIn);
        Assert.True(server.TriggersFormatting(';'));
        Assert.True(server.TriggersFormatting('\n'));
        Assert.True(server.TriggersFormatting('}'));
        Assert.False(server.TriggersFormatting(':'));
        Assert.Null(await server.FormatOnType("main.cs", 2, 9, ':', 2, true));
        var document = new UITextDocument { Text = "\n\naa🙂👍🏽;z" };
        document.MoveTo(new(2, 0));
        for (int i = 0; i < 5; i++)
            document.MoveHorizontally(1, selecting: false);
        Assert.Equal(5, document.GraphemeColumn(document.Caret));
        var formatting = server.FormatOnType("main.cs", document.Caret.Line, document.Caret.Column, ';', 2, false);
        var request = ReadMessage(serverIn);
        Assert.Equal("textDocument/onTypeFormatting", request["method"]!.GetValue<string>());
        Assert.Equal(2, request["params"]!["position"]!["line"]!.GetValue<int>());
        Assert.Equal(9, request["params"]!["position"]!["character"]!.GetValue<int>());
        Assert.Equal(";", request["params"]!["ch"]!.GetValue<string>());
        Assert.Equal(2, request["params"]!["options"]!["tabSize"]!.GetValue<int>());
        Assert.False(request["params"]!["options"]!["insertSpaces"]!.GetValue<bool>());
        Write(fromServer, new JsonObject { ["id"] = request["id"]!.DeepClone(), ["result"] = JsonNode.Parse("""
            [{"range":{"start":{"line":2,"character":6},"end":{"line":2,"character":8}},"newText":""}]
            """) }.ToJsonString());
        var edit = Assert.Single((await formatting)!);
        Assert.Equal(new LanguageServerEdit(2, 6, 2, 8, ""), edit);
        Assert.True(document.ApplyEdits([new UITextEdit(new(2, 6), new(2, 8), "")]));
        Assert.Equal("aa🙂👍;z", document.LineAt(2));
        Assert.Equal(new UITextPosition(2, 7), document.Caret);
        fromServer.Dispose();
        Assert.True(await Task.Run(() => WaitFor(() => server.Failure is not null)));
    }
}
