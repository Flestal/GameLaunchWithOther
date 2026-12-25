using System.IO;
using System.Text.RegularExpressions;
using GameLaunchWithOther.Models;

namespace GameLaunchWithOther.Services;

public static class ShortcutResolver
{
    // Matches Squirrel/Electron shortcut args like: --processStart Discord.exe or --processStart="App.exe"
    private static readonly Regex ProcessStartRegex = new(
        @"--processStart(?:=|\s+)(?:""([^""]+)""|(\S+))",
        RegexOptions.IgnoreCase | RegexOptions.Compiled);

    public static CompanionApp CreateFromDroppedPath(string filePath)
    {
        var ext = Path.GetExtension(filePath);
        if (ext.Equals(".lnk", StringComparison.OrdinalIgnoreCase))
        {
            var resolved = TryResolveLnk(filePath);
            if (resolved != null)
                return resolved;
        }

        var name = Path.GetFileNameWithoutExtension(filePath);
        var dir = Path.GetDirectoryName(filePath) ?? string.Empty;
        return new CompanionApp
        {
            Name = name,
            Path = filePath,
            Arguments = string.Empty,
            WorkingDirectory = dir,
            ProcessName = string.Empty,
            Enabled = true,
            CloseOnExit = true,
            ForceTerminate = false,
            SkipIfRunning = true
        };
    }

    public static string ExtractWrappedProcessName(string arguments)
    {
        if (string.IsNullOrWhiteSpace(arguments))
            return string.Empty;

        var m = ProcessStartRegex.Match(arguments);
        if (!m.Success)
            return string.Empty;

        var raw = !string.IsNullOrWhiteSpace(m.Groups[1].Value)
            ? m.Groups[1].Value
            : m.Groups[2].Value;

        var fileName = Path.GetFileName(raw.Trim());
        return string.IsNullOrWhiteSpace(fileName) ? string.Empty : fileName;
    }

    private static CompanionApp? TryResolveLnk(string lnkPath)
    {
        try
        {
            var shellType = Type.GetTypeFromProgID("WScript.Shell");
            if (shellType == null)
                return null;

            dynamic? shell = Activator.CreateInstance(shellType);
            if (shell == null)
                return null;

            dynamic shortcut = shell.CreateShortcut(lnkPath);
            string targetPath = shortcut.TargetPath ?? string.Empty;
            string arguments = shortcut.Arguments ?? string.Empty;
            string workingDir = shortcut.WorkingDirectory ?? string.Empty;

            if (string.IsNullOrWhiteSpace(targetPath))
                return null;

            if (string.IsNullOrWhiteSpace(workingDir))
                workingDir = Path.GetDirectoryName(targetPath) ?? string.Empty;

            var name = Path.GetFileNameWithoutExtension(lnkPath);
            if (string.IsNullOrWhiteSpace(name))
                name = Path.GetFileNameWithoutExtension(targetPath);

            var wrappedProcess = ExtractWrappedProcessName(arguments);

            return new CompanionApp
            {
                Name = name,
                Path = targetPath,
                Arguments = arguments,
                WorkingDirectory = workingDir,
                ProcessName = wrappedProcess,
                Enabled = true,
                CloseOnExit = true,
                ForceTerminate = false,
                SkipIfRunning = true
            };
        }
        catch
        {
            return null;
        }
    }
}
