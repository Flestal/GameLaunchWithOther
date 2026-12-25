using System.IO;
using GameLaunchWithOther.Models;

namespace GameLaunchWithOther.Services;

public static class ShortcutResolver
{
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
            Enabled = true,
            CloseOnExit = true,
            SkipIfRunning = true
        };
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

            return new CompanionApp
            {
                Name = name,
                Path = targetPath,
                Arguments = arguments,
                WorkingDirectory = workingDir,
                Enabled = true,
                CloseOnExit = true,
                SkipIfRunning = true
            };
        }
        catch
        {
            return null;
        }
    }
}
