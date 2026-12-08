using System;
using System.IO;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace Horizon.HotReload.Reloader;

internal static class Program
{
    public static int Main(string[] args)
    {
        Console.InputEncoding = new UTF8Encoding(encoderShouldEmitUTF8Identifier: false);
        Console.OutputEncoding = new UTF8Encoding(encoderShouldEmitUTF8Identifier: false);

        using var session = new HotReloadSession();
        using TextReader reader = Console.In;
        using TextWriter writer = Console.Out;

        string? line;
        while ((line = reader.ReadLine()) is not null)
        {
            line = line.TrimStart('\uFEFF');
            if (string.IsNullOrWhiteSpace(line))
                continue;

            JsonObject? request = null;
            long? requestId = null;
            try
            {
                request = JsonNode.Parse(line) as JsonObject;
                if (request is null)
                {
                    WriteResponse(writer, MakeError(null, "Expected JSON object."));
                    continue;
                }

                requestId = HotReloadSession.TryGetInt64(request, "requestId");
                string? type = HotReloadSession.TryGetString(request, "type");

                if (string.Equals(type, "snapshot_sources", StringComparison.Ordinal))
                {
                    JsonObject response = session.SnapshotSources(request, requestId);
                    WriteResponse(writer, response);
                }
                else if (string.Equals(type, "load_project", StringComparison.Ordinal))
                {
                    JsonObject response = session.LoadProject(request, requestId);
                    WriteResponse(writer, response);
                }
                else if (string.Equals(type, "apply_file_edit", StringComparison.Ordinal))
                {
                    JsonObject response = session.ApplyFileEdit(request, requestId);
                    WriteResponse(writer, response);
                }
                else if (string.Equals(type, "shutdown", StringComparison.Ordinal))
                {
                    var ack = new JsonObject
                    {
                        ["type"] = "shutdown_ack",
                        ["ok"] = true,
                    };
                    if (requestId.HasValue)
                        ack["requestId"] = requestId.Value;
                    WriteResponse(writer, ack);
                    break;
                }
                else
                {
                    WriteResponse(writer, MakeError(requestId, $"Unknown message type '{type ?? "<null>"}'."));
                }
            }
            catch (Exception ex)
            {
                WriteResponse(writer, MakeError(requestId, ex.Message));
            }
        }

        return 0;
    }

    private static void WriteResponse(TextWriter writer, JsonObject payload)
    {
        writer.WriteLine(payload.ToJsonString(new JsonSerializerOptions { WriteIndented = false }));
        writer.Flush();
    }

    private static JsonObject MakeError(long? requestId, string message)
    {
        var obj = new JsonObject
        {
            ["type"] = "error",
            ["ok"] = false,
            ["error"] = message,
        };
        if (requestId.HasValue)
            obj["requestId"] = requestId.Value;
        return obj;
    }
}
