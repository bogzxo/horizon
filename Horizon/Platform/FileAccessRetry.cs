namespace Horizon.Platform;

/// <summary>Retries brief Windows file-sharing conflicts without retrying unrelated I/O failures.</summary>
public static class FileAccessRetry
{
    private static ReadOnlySpan<int> Delays => [10, 25, 50, 100];

    public static T Run<T>(Func<T> operation, bool retryMissing = false)
    {
        for (int attempt = 0; ; attempt++)
        {
            try { return operation(); }
            catch (FileNotFoundException) when (retryMissing && attempt < 3 && OperatingSystem.IsWindows())
            {
                // ReplaceFile can briefly leave neither version accessible by its target name.
                Thread.Sleep(1 << attempt);
            }
            catch (IOException error) when (attempt < Delays.Length && IsTransient(error))
            {
                Thread.Sleep(Delays[attempt]);
            }
        }
    }

    public static void Run(Action operation) =>
        Run(() => { operation(); return true; });

    private static bool IsTransient(IOException error) =>
        OperatingSystem.IsWindows() && error.HResult is
            unchecked((int)0x80070020) or // ERROR_SHARING_VIOLATION
            unchecked((int)0x80070021) or // ERROR_LOCK_VIOLATION
            unchecked((int)0x80070497);   // ERROR_UNABLE_TO_REMOVE_REPLACED
}
