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

    public class ProfileHintInfo
    {
        public List<string> UnclosedNoForce { get; set; } = new();
        public List<string> TerminateFailed { get; set; } = new();
        public bool IsEmpty => UnclosedNoForce.Count == 0 && TerminateFailed.Count == 0;
    }

    public static string GetHintsPath(string baseDir)
        => Path.Combine(baseDir, "runner_hints.json");

    public static Dictionary<string, ProfileHintInfo> LoadProfileHints(string baseDir)
    {
        var path = GetHintsPath(baseDir);
        var result = new Dictionary<string, ProfileHintInfo>(StringComparer.OrdinalIgnoreCase);
        if (!File.Exists(path))
            return result;

        try
        {
            var json = File.ReadAllText(path, Encoding.UTF8);
            using var doc = JsonDocument.Parse(json);
            if (doc.RootElement.ValueKind != JsonValueKind.Object)
                return result;

            foreach (var prop in doc.RootElement.EnumerateObject())
            {
                var info = new ProfileHintInfo();
                if (prop.Value.ValueKind == JsonValueKind.Array)
                {
                    // Legacy array format compatibility
                    foreach (var el in prop.Value.EnumerateArray())
                    {
                        var s = el.GetString();
                        if (!string.IsNullOrWhiteSpace(s))
                            info.UnclosedNoForce.Add(s);
                    }
                }
                else if (prop.Value.ValueKind == JsonValueKind.Object)
                {
                    if (prop.Value.TryGetProperty("unclosedNoForce", out var uArr) && uArr.ValueKind == JsonValueKind.Array)
                    {
                        foreach (var el in uArr.EnumerateArray())
                        {
                            var s = el.GetString();
                            if (!string.IsNullOrWhiteSpace(s))
                                info.UnclosedNoForce.Add(s);
                        }
                    }
                    if (prop.Value.TryGetProperty("terminateFailed", out var fArr) && fArr.ValueKind == JsonValueKind.Array)
                    {
                        foreach (var el in fArr.EnumerateArray())
                        {
                            var s = el.GetString();
                            if (!string.IsNullOrWhiteSpace(s))
                                info.TerminateFailed.Add(s);
                        }
                    }
                }

                if (!info.IsEmpty)
                    result[prop.Name] = info;
            }
        }
        catch
        {
            // Ignore malformed hint files
        }

        return result;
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
            var hints = LoadProfileHints(baseDir);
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
