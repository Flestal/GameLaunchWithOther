using System.IO;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using GameLaunchWithOther.Models;

namespace GameLaunchWithOther.Services;

public static class ProfileStorage
{
    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        PropertyNameCaseInsensitive = true,
        WriteIndented = true,
        Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping
    };

    public static string GetProfilesDir(string baseDir)
        => Path.Combine(baseDir, "profiles");

    public static string GetProfilePath(string baseDir, string profileId)
        => Path.Combine(GetProfilesDir(baseDir), $"{SanitizeProfileId(profileId)}.json");

    public static List<GameProfile> LoadAll(string baseDir)
    {
        var dir = GetProfilesDir(baseDir);
        var result = new List<GameProfile>();
        if (!Directory.Exists(dir))
            return result;

        foreach (var file in Directory.GetFiles(dir, "*.json").OrderBy(f => f, StringComparer.OrdinalIgnoreCase))
        {
            try
            {
                var json = File.ReadAllText(file, Encoding.UTF8);
                var profile = JsonSerializer.Deserialize<GameProfile>(json, JsonOptions);
                if (profile != null)
                {
                    if (string.IsNullOrWhiteSpace(profile.ProfileId))
                        profile.ProfileId = Path.GetFileNameWithoutExtension(file);
                    if (string.IsNullOrWhiteSpace(profile.GameName))
                        profile.GameName = profile.ProfileId;
                    profile.Companions ??= new List<CompanionApp>();
                    result.Add(profile);
                }
            }
            catch
            {
                // Ignore unreadable or malformed JSON files
            }
        }

        return result;
    }

    public static string Save(string baseDir, GameProfile profile)
    {
        var dir = GetProfilesDir(baseDir);
        Directory.CreateDirectory(dir);

        profile.Version = 1;
        profile.ProfileId = SanitizeProfileId(profile.ProfileId);
        if (string.IsNullOrWhiteSpace(profile.ProfileId))
            throw new InvalidOperationException("프로필 ID가 비어 있습니다.");

        if (profile.LauncherGraceSeconds < 3)
            profile.LauncherGraceSeconds = 3;
        if (profile.LauncherGraceSeconds > 600)
            profile.LauncherGraceSeconds = 600;

        var path = GetProfilePath(baseDir, profile.ProfileId);
        var json = JsonSerializer.Serialize(profile, JsonOptions);
        File.WriteAllText(path, json, new UTF8Encoding(false));
        return path;
    }

    public static void Delete(string baseDir, string profileId)
    {
        var path = GetProfilePath(baseDir, profileId);
        if (File.Exists(path))
            File.Delete(path);
        ClearUnclosedHint(baseDir, profileId);
    }

    public static string GetHintsPath(string baseDir)
        => Path.Combine(baseDir, "runner_hints.json");

    public static Dictionary<string, List<string>> LoadUnclosedHints(string baseDir)
    {
        var path = GetHintsPath(baseDir);
        if (!File.Exists(path))
            return new Dictionary<string, List<string>>(StringComparer.OrdinalIgnoreCase);

        try
        {
            var json = File.ReadAllText(path, Encoding.UTF8);
            var raw = JsonSerializer.Deserialize<Dictionary<string, List<string>>>(json, JsonOptions);
            var result = new Dictionary<string, List<string>>(StringComparer.OrdinalIgnoreCase);
            if (raw != null)
            {
                foreach (var kv in raw)
                {
                    if (kv.Value is { Count: > 0 })
                        result[kv.Key] = kv.Value;
                }
            }
            return result;
        }
        catch
        {
            return new Dictionary<string, List<string>>(StringComparer.OrdinalIgnoreCase);
        }
    }

    public static void ClearUnclosedHint(string baseDir, string profileId)
    {
        if (string.IsNullOrWhiteSpace(profileId))
            return;

        var path = GetHintsPath(baseDir);
        if (!File.Exists(path))
            return;

        try
        {
            var hints = LoadUnclosedHints(baseDir);
            if (!hints.Remove(profileId))
                return;

            if (hints.Count == 0)
            {
                File.Delete(path);
            }
            else
            {
                var json = JsonSerializer.Serialize(hints, JsonOptions);
                File.WriteAllText(path, json, new UTF8Encoding(false));
            }
        }
        catch
        {
            // Ignore non-fatal hint cleanup errors
        }
    }

    public static string SanitizeProfileId(string raw)
    {
        if (string.IsNullOrWhiteSpace(raw))
            return string.Empty;

        var invalid = Path.GetInvalidFileNameChars();
        var sb = new StringBuilder(raw.Length);
        foreach (var ch in raw.Trim())
        {
            if (Array.IndexOf(invalid, ch) >= 0)
                continue;
            if (ch == ' ')
                sb.Append('_');
            else
                sb.Append(ch);
        }

        var cleaned = sb.ToString().Trim('_', '.');
        return cleaned;
    }
}
