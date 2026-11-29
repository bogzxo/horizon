using System.Runtime.InteropServices;
using System.Runtime.Versioning;

namespace Horizon.Platform.Desktop;

/// <summary>
/// Native macOS Finder open, multi-open, save, folder panels (<c>NSOpenPanel</c> / <c>NSSavePanel</c>) and alert sheets
/// (<c>NSAlert</c>), presented as window-attached sheets via <c>beginSheetModalForWindow:completionHandler:</c> when a
/// valid key/main window exists (falling back cleanly to <c>runModal</c> when headless). Runs on the AppKit main thread
/// through <see cref="MacMain"/>, <see cref="MacObjC"/>, and <see cref="MacBlocks"/> with zero reflection for NativeAOT.
/// </summary>
[SupportedOSPlatform("macos")]
internal sealed class MacDialogs : IPlatformDialogs
{
    private const nint NSModalResponseOK = 1;
    private const nint NSAlertFirstButtonReturn = 1000;
    private const long NSAlertStyleWarning = 0;
    private const long NSAlertStyleCritical = 2;
    private const string UniformTypeIdentifiers = "/System/Library/Frameworks/UniformTypeIdentifiers.framework/UniformTypeIdentifiers";

    private static int utiLoaded;

    public Task<string?> OpenFile(string title, string directory, IReadOnlyList<(string Name, string Pattern)> filter, string picked = "") =>
        RunPanelAsync<string?>(
            createPanel: () =>
            {
                nint panel = MacObjC.Send(MacObjC.Class("NSOpenPanel"), MacObjC.Sel("openPanel"));
                if (panel == 0)
                    return 0;

                ConfigureCommon(panel, title, directory, picked, filter);
                MacObjC.SendVoid(panel, MacObjC.Sel("setCanChooseFiles:"), true);
                MacObjC.SendVoid(panel, MacObjC.Sel("setCanChooseDirectories:"), false);
                MacObjC.SendVoid(panel, MacObjC.Sel("setAllowsMultipleSelection:"), false);
                return panel;
            },
            extractResult: ExtractSinglePath,
            defaultValue: null);

    public Task<string[]?> OpenFiles(string title, string? startFolder = null, IReadOnlyList<FileFilter>? filters = null)
    {
        (string Name, string Pattern)[]? tuples = null;
        if (filters is { Count: > 0 })
        {
            tuples = new (string Name, string Pattern)[filters.Count];
            for (int i = 0; i < filters.Count; i++)
                tuples[i] = (filters[i].Name, filters[i].Pattern);
        }

        return RunPanelAsync<string[]?>(
            createPanel: () =>
            {
                nint panel = MacObjC.Send(MacObjC.Class("NSOpenPanel"), MacObjC.Sel("openPanel"));
                if (panel == 0)
                    return 0;

                ConfigureCommon(panel, title, startFolder ?? string.Empty, string.Empty, tuples);
                MacObjC.SendVoid(panel, MacObjC.Sel("setCanChooseFiles:"), true);
                MacObjC.SendVoid(panel, MacObjC.Sel("setCanChooseDirectories:"), false);
                MacObjC.SendVoid(panel, MacObjC.Sel("setAllowsMultipleSelection:"), true);
                return panel;
            },
            extractResult: ExtractMultiplePaths,
            defaultValue: null);
    }

    public Task<string?> OpenFolder(string title, string directory) =>
        RunPanelAsync<string?>(
            createPanel: () =>
            {
                nint panel = MacObjC.Send(MacObjC.Class("NSOpenPanel"), MacObjC.Sel("openPanel"));
                if (panel == 0)
                    return 0;

                ConfigureCommon(panel, title, directory, string.Empty, null);
                MacObjC.SendVoid(panel, MacObjC.Sel("setCanChooseFiles:"), false);
                MacObjC.SendVoid(panel, MacObjC.Sel("setCanChooseDirectories:"), true);
                MacObjC.SendVoid(panel, MacObjC.Sel("setAllowsMultipleSelection:"), false);
                return panel;
            },
            extractResult: ExtractSinglePath,
            defaultValue: null);

    public Task<string?> SaveFile(string title, string directory, string name, IReadOnlyList<(string Name, string Pattern)> filter) =>
        RunPanelAsync<string?>(
            createPanel: () =>
            {
                nint panel = MacObjC.Send(MacObjC.Class("NSSavePanel"), MacObjC.Sel("savePanel"));
                if (panel == 0)
                    return 0;

                ConfigureCommon(panel, title, directory, name, filter);
                return panel;
            },
            extractResult: ExtractSinglePath,
            defaultValue: null);

    public Task<bool> ConfirmAlert(string title, string message, string confirmLabel = "OK", string cancelLabel = "Cancel", bool critical = false)
    {
        if (!OperatingSystem.IsMacOS())
            return Task.FromResult(false);

        if (!MacMain.IsMainThread && MacMain.Poster is null)
            return Task.FromResult(false);

        var tcs = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        MacMain.Run(() =>
        {
            nint alert = 0;
            try
            {
                alert = MacObjC.New("NSAlert");
                if (alert == 0)
                {
                    tcs.TrySetResult(false);
                    return;
                }

                MacObjC.SendVoid(alert, MacObjC.Sel("setMessageText:"), MacObjC.NSString(title));
                MacObjC.SendVoid(alert, MacObjC.Sel("setInformativeText:"), MacObjC.NSString(message));
                MacObjC.SendVoid(alert, MacObjC.Sel("setAlertStyle:"), critical ? NSAlertStyleCritical : NSAlertStyleWarning);

                nint addButton = MacObjC.Sel("addButtonWithTitle:");
                nint confirmBtn = MacObjC.Send(alert, addButton, MacObjC.NSString(string.IsNullOrEmpty(confirmLabel) ? "OK" : confirmLabel));
                if (critical && confirmBtn != 0 && MacObjC.RespondsTo(confirmBtn, MacObjC.Sel("setHasDestructiveAction:")))
                    MacObjC.SendVoid(confirmBtn, MacObjC.Sel("setHasDestructiveAction:"), true);

                if (!string.IsNullOrEmpty(cancelLabel))
                    MacObjC.Send(alert, addButton, MacObjC.NSString(cancelLabel));

                nint window = FindSheetWindow();
                if (window != 0 && MacBlocks.IsAvailable && MacObjC.RespondsTo(alert, MacObjC.Sel("beginSheetModalForWindow:completionHandler:")))
                {
                    nint ownedAlert = alert;
                    alert = 0; // Ownership transferred to callback/dropped handler.
                    bool started = MacBlocks.InvokeWithIntCallback(
                        response =>
                        {
                            try { tcs.TrySetResult(response == NSAlertFirstButtonReturn); }
                            finally
                            {
                                MacObjC.Release(ownedAlert);
                                MacMain.WakeHost();
                            }
                        },
                        onDropped: () =>
                        {
                            try { tcs.TrySetResult(false); }
                            finally
                            {
                                MacObjC.Release(ownedAlert);
                                MacMain.WakeHost();
                            }
                        },
                        block => MacObjC.SendVoid(ownedAlert, MacObjC.Sel("beginSheetModalForWindow:completionHandler:"), window, block));

                    if (started)
                        return;

                    alert = ownedAlert;
                }

                nint modalResponse = MacObjC.SendInt(alert, MacObjC.Sel("runModal"));
                tcs.TrySetResult(modalResponse == NSAlertFirstButtonReturn);
                MacMain.WakeHost();
            }
            catch (Exception)
            {
                tcs.TrySetResult(false);
                MacMain.WakeHost();
            }
            finally
            {
                if (alert != 0)
                    MacObjC.Release(alert);
            }
        });

        return tcs.Task;
    }

    private static Task<T> RunPanelAsync<T>(Func<nint> createPanel, Func<nint, nint, T> extractResult, T defaultValue)
    {
        if (!OperatingSystem.IsMacOS())
            return Task.FromResult(defaultValue);

        if (!MacMain.IsMainThread && MacMain.Poster is null)
            return Task.FromResult(defaultValue);

        var tcs = new TaskCompletionSource<T>(TaskCreationOptions.RunContinuationsAsynchronously);
        MacMain.Run(() =>
        {
            try
            {
                nint panel = createPanel();
                if (panel == 0)
                {
                    tcs.TrySetResult(defaultValue);
                    return;
                }

                nint window = FindSheetWindow();
                if (window != 0 && MacBlocks.IsAvailable && MacObjC.RespondsTo(panel, MacObjC.Sel("beginSheetModalForWindow:completionHandler:")))
                {
                    nint retainedPanel = MacObjC.Retain(panel);
                    bool started = MacBlocks.InvokeWithIntCallback(
                        response =>
                        {
                            try { tcs.TrySetResult(extractResult(retainedPanel, response)); }
                            catch (Exception) { tcs.TrySetResult(defaultValue); }
                            finally
                            {
                                MacObjC.Release(retainedPanel);
                                MacMain.WakeHost();
                            }
                        },
                        onDropped: () =>
                        {
                            try { tcs.TrySetResult(defaultValue); }
                            finally
                            {
                                MacObjC.Release(retainedPanel);
                                MacMain.WakeHost();
                            }
                        },
                        block => MacObjC.SendVoid(retainedPanel, MacObjC.Sel("beginSheetModalForWindow:completionHandler:"), window, block));

                    if (started)
                        return;

                    MacObjC.Release(retainedPanel);
                }

                nint modalResponse = MacObjC.SendInt(panel, MacObjC.Sel("runModal"));
                tcs.TrySetResult(extractResult(panel, modalResponse));
                MacMain.WakeHost();
            }
            catch (Exception)
            {
                tcs.TrySetResult(defaultValue);
                MacMain.WakeHost();
            }
        });

        return tcs.Task;
    }

    private static nint FindSheetWindow()
    {
        nint app = MacObjC.SharedApplication;
        if (app != 0)
        {
            nint key = MacObjC.Send(app, MacObjC.Sel("keyWindow"));
            if (key != 0 && MacObjC.SendBool(key, MacObjC.Sel("isVisible")))
                return key;

            nint main = MacObjC.Send(app, MacObjC.Sel("mainWindow"));
            if (main != 0 && MacObjC.SendBool(main, MacObjC.Sel("isVisible")))
                return main;
        }

        nint hostWindow = MacMain.MainWindow;
        if (hostWindow != 0 && MacObjC.SendBool(hostWindow, MacObjC.Sel("isVisible")))
            return hostWindow;

        return 0;
    }

    private static void ConfigureCommon(nint panel, string title, string directory, string nameField, IReadOnlyList<(string Name, string Pattern)>? filter)
    {
        if (!string.IsNullOrEmpty(title))
            MacObjC.SendVoid(panel, MacObjC.Sel("setTitle:"), MacObjC.NSString(title));

        MacObjC.SendVoid(panel, MacObjC.Sel("setCanCreateDirectories:"), true);

        if (!string.IsNullOrEmpty(directory) && Directory.Exists(directory))
        {
            nint url = MacObjC.Send(MacObjC.Class("NSURL"), MacObjC.Sel("fileURLWithPath:"), MacObjC.NSString(directory));
            if (url != 0)
                MacObjC.SendVoid(panel, MacObjC.Sel("setDirectoryURL:"), url);
        }

        if (!string.IsNullOrEmpty(nameField))
            MacObjC.SendVoid(panel, MacObjC.Sel("setNameFieldStringValue:"), MacObjC.NSString(nameField));

        ApplyFilters(panel, filter);
    }

    private static void ApplyFilters(nint panel, IReadOnlyList<(string Name, string Pattern)>? filter)
    {
        string[] extensions = PlatformDialogFilters.ExtensionsOf(filter);
        if (extensions.Length == 0)
            return;

        nint arrayClass = MacObjC.Class("NSMutableArray");
        if (arrayClass == 0)
            return;

        nint utTypeClass = FindUTTypeClass();
        nint setAllowedContentTypes = MacObjC.Sel("setAllowedContentTypes:");
        if (utTypeClass != 0 && MacObjC.RespondsTo(panel, setAllowedContentTypes))
        {
            nint types = MacObjC.Send(arrayClass, MacObjC.Sel("array"));
            nint typeWithExtension = MacObjC.Sel("typeWithFilenameExtension:");
            nint addObject = MacObjC.Sel("addObject:");
            bool allResolved = true;

            for (int i = 0; i < extensions.Length; i++)
            {
                nint ut = MacObjC.Send(utTypeClass, typeWithExtension, MacObjC.NSString(extensions[i]));
                if (ut != 0)
                    MacObjC.SendVoid(types, addObject, ut);
                else
                    allResolved = false;
            }

            if (allResolved && MacObjC.SendUInt(types, MacObjC.Sel("count")) > 0)
            {
                MacObjC.SendVoid(panel, setAllowedContentTypes, types);
                return;
            }
        }

        nint setAllowedFileTypes = MacObjC.Sel("setAllowedFileTypes:");
        if (MacObjC.RespondsTo(panel, setAllowedFileTypes))
        {
            nint names = MacObjC.Send(arrayClass, MacObjC.Sel("array"));
            nint addObject = MacObjC.Sel("addObject:");
            for (int i = 0; i < extensions.Length; i++)
                MacObjC.SendVoid(names, addObject, MacObjC.NSString(extensions[i]));

            MacObjC.SendVoid(panel, setAllowedFileTypes, names);
        }
    }

    private static nint FindUTTypeClass()
    {
        nint utType = MacObjC.Class("UTType");
        if (utType == 0 && Interlocked.Exchange(ref utiLoaded, 1) == 0)
        {
            _ = NativeLibrary.TryLoad(UniformTypeIdentifiers, out _);
            utType = MacObjC.Class("UTType");
        }
        return utType;
    }

    private static string? ExtractSinglePath(nint panel, nint response)
    {
        if (response != NSModalResponseOK)
            return null;

        nint url = MacObjC.Send(panel, MacObjC.Sel("URL"));
        if (url == 0)
            return null;

        nint path = MacObjC.Send(url, MacObjC.Sel("path"));
        return MacObjC.ToManaged(path);
    }

    private static string[]? ExtractMultiplePaths(nint panel, nint response)
    {
        if (response != NSModalResponseOK)
            return null;

        nint urls = MacObjC.Send(panel, MacObjC.Sel("URLs"));
        if (urls == 0)
            return null;

        nuint count = MacObjC.SendUInt(urls, MacObjC.Sel("count"));
        if (count == 0)
            return null;

        var results = new List<string>((int)Math.Min(count, 4096));
        nint objectAtIndex = MacObjC.Sel("objectAtIndex:");
        nint pathSel = MacObjC.Sel("path");
        for (nuint i = 0; i < count; i++)
        {
            nint url = MacObjC.Send(urls, objectAtIndex, i);
            if (url == 0)
                continue;

            string? path = MacObjC.ToManaged(MacObjC.Send(url, pathSel));
            if (!string.IsNullOrEmpty(path))
                results.Add(path);
        }

        return results.Count == 0 ? null : [.. results];
    }
}
