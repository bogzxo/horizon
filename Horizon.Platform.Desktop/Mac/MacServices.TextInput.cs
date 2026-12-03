namespace Horizon.Platform.Desktop;

internal static partial class MacServices
{
    static partial void InstallTextInput(DesktopWindow window)
    {
        if (!DesktopWindow.UsesSdl || window.CocoaHandle == 0)
            return;

        MacTextInputClient.Attach(window.CocoaHandle);
        if (Array.Exists(Environment.GetCommandLineArgs(), arg => arg == "--selftest"))
        {
            Func<string, string, int, int, bool> exercise = MacTextInputClient.Exercise;
            AppContext.SetData("Horizon.Mac.TextInputSelfTest", exercise);
        }
    }

    static partial void DisposeTextInput()
    {
        AppContext.SetData("Horizon.Mac.TextInputSelfTest", null);
        MacTextInputClient.Detach();
    }
}
