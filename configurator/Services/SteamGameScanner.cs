using System.IO;
using System.Text.RegularExpressions;
using GameLaunchWithOther.Models;
using Microsoft.Win32;

namespace GameLaunchWithOther.Services;

public static class SteamGameScanner
{
    private static readonly Regex KeyValueRegex = new(
        "^\\s*\"([^\"]+)\"\\s+\"([^\"]*)\"",
        RegexOptions.Compiled);

    private static readonly HashSet<string> IgnoredAppIds = new(StringComparer.OrdinalIgnoreCase)
    {
        "228980" // Steamworks Common Redistributables
    };

    public static List<SteamGameInfo> ScanInstalledGames()
    {
        var games = new Dictionary<string, SteamGameInfo>(StringComparer.OrdinalIgnoreCase);
        var steamPath = FindSteamInstallPath();
        if (string.IsNullOrWhiteSpace(steamPath) || !Directory.Exists(steamPath))
            return new List<SteamGameInfo>();

        var libraryFolders = new HashSet<string>(StringComparer.OrdinalIgnoreCase) { steamPath };
        var vdfPath = Path.Combine(steamPath, "steamapps", "libraryfolders.vdf");
        if (File.Exists(vdfPath))
        {
            foreach (var dir in ParseLibraryFolders(vdfPath))
            {
                if (Directory.Exists(dir))
                    libraryFolders.Add(dir);
            }
        }

        foreach (var library in libraryFolders)
        {
            var steamAppsDir = Path.Combine(library, "steamapps");
            if (!Directory.Exists(steamAppsDir))
                continue;

            IEnumerable<string> manifests;
            try
            {
                manifests = Directory.EnumerateFiles(steamAppsDir, "appmanifest_*.acf");
            }
            catch
            {
                continue;
            }

            foreach (var manifest in manifests)
            {
                var info = ParseAppManifest(manifest, steamAppsDir);
                if (info != null && !IgnoredAppIds.Contains(info.AppId))
                {
                    games[info.AppId] = info;
                }
            }
        }

        return games.Values
            .OrderBy(g => g.Name, StringComparer.OrdinalIgnoreCase)
            .ToList();
    }

    public static string? FindSteamInstallPath()
    {
        try
        {
            using var cu = Registry.CurrentUser.OpenSubKey(@"Software\Valve\Steam");
            var path = cu?.GetValue("SteamPath") as string;
            if (!string.IsNullOrWhiteSpace(path))
                return path.Replace('/', '\\');
        }
        catch { }

        try
        {
            using var lm = Registry.LocalMachine.OpenSubKey(@"SOFTWARE\WOW6432Node\Valve\Steam");
            var path = lm?.GetValue("InstallPath") as string;
            if (!string.IsNullOrWhiteSpace(path))
                return path;
        }
        catch { }

        const string defaultPath = @"C:\Program Files (x86)\Steam";
        return Directory.Exists(defaultPath) ? defaultPath : null;
    }

    private static IEnumerable<string> ParseLibraryFolders(string vdfPath)
    {
        var result = new List<string>();
        try
        {
            foreach (var line in File.ReadLines(vdfPath))
            {
                var m = KeyValueRegex.Match(line);
                if (!m.Success) continue;

                var key = m.Groups[1].Value;
                var val = m.Groups[2].Value.Replace(@"\\", @"\");

                if (key.Equals("path", StringComparison.OrdinalIgnoreCase) && !string.IsNullOrWhiteSpace(val))
                {
                    result.Add(val);
                }
                else if (int.TryParse(key, out _) && val.Contains(':'))
                {
                    // Legacy libraryfolders.vdf format: "1" "D:\\SteamLibrary"
                    result.Add(val);
                }
            }
        }
        catch { }
        return result;
    }

    private static SteamGameInfo? ParseAppManifest(string acfPath, string steamAppsDir)
    {
        try
        {
            string appId = string.Empty;
            string name = string.Empty;
            string installDir = string.Empty;

            foreach (var line in File.ReadLines(acfPath))
            {
                var m = KeyValueRegex.Match(line);
                if (!m.Success) continue;

                var key = m.Groups[1].Value;
                var val = m.Groups[2].Value;

                if (key.Equals("appid", StringComparison.OrdinalIgnoreCase))
                    appId = val;
                else if (key.Equals("name", StringComparison.OrdinalIgnoreCase))
                    name = val;
                else if (key.Equals("installdir", StringComparison.OrdinalIgnoreCase))
                    installDir = val;

                if (!string.IsNullOrEmpty(appId) && !string.IsNullOrEmpty(name) && !string.IsNullOrEmpty(installDir))
                    break;
            }

            if (string.IsNullOrWhiteSpace(appId) || string.IsNullOrWhiteSpace(name))
                return null;

            return new SteamGameInfo
            {
                AppId = appId,
                Name = name,
                InstallDir = string.IsNullOrWhiteSpace(installDir)
                    ? string.Empty
                    : Path.Combine(steamAppsDir, "common", installDir)
            };
        }
        catch
        {
            return null;
        }
    }
}
