using System.ComponentModel;
using System.Runtime.CompilerServices;

namespace GameLaunchWithOther.Models;

public class CompanionApp : INotifyPropertyChanged
{
    private string _name = string.Empty;
    private string _path = string.Empty;
    private string _arguments = string.Empty;
    private string _workingDirectory = string.Empty;
    private string _processName = string.Empty;
    private bool _enabled = true;
    private bool _closeOnExit = true;
    private bool _forceTerminate = false;
    private bool _skipIfRunning = true;

    public string Name
    {
        get => _name;
        set => SetField(ref _name, value);
    }

    public string Path
    {
        get => _path;
        set => SetField(ref _path, value);
    }

    public string Arguments
    {
        get => _arguments;
        set => SetField(ref _arguments, value);
    }

    public string WorkingDirectory
    {
        get => _workingDirectory;
        set => SetField(ref _workingDirectory, value);
    }

    public string ProcessName
    {
        get => _processName;
        set => SetField(ref _processName, value);
    }

    public bool Enabled
    {
        get => _enabled;
        set => SetField(ref _enabled, value);
    }

    public bool CloseOnExit
    {
        get => _closeOnExit;
        set => SetField(ref _closeOnExit, value);
    }

    public bool ForceTerminate
    {
        get => _forceTerminate;
        set => SetField(ref _forceTerminate, value);
    }

    public bool SkipIfRunning
    {
        get => _skipIfRunning;
        set => SetField(ref _skipIfRunning, value);
    }

    public event PropertyChangedEventHandler? PropertyChanged;

    protected void OnPropertyChanged([CallerMemberName] string? propertyName = null)
        => PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(propertyName));

    protected bool SetField<T>(ref T field, T value, [CallerMemberName] string? propertyName = null)
    {
        if (EqualityComparer<T>.Default.Equals(field, value)) return false;
        field = value;
        OnPropertyChanged(propertyName);
        return true;
    }
}

public class GameProfile
{
    public int Version { get; set; } = 1;
    public string ProfileId { get; set; } = string.Empty;
    public string GameName { get; set; } = string.Empty;
    public string SteamAppId { get; set; } = string.Empty;
    public bool HasOwnLauncher { get; set; }
    public string TargetProcessName { get; set; } = string.Empty;
    public bool LaunchCompanionsWhenTargetStarts { get; set; }
    public bool WaitWhileLauncherAlive { get; set; } = true;
    public int LauncherGraceSeconds { get; set; } = 25;
    public int CloseGraceSeconds { get; set; } = 5;
    public List<CompanionApp> Companions { get; set; } = new();
}

public class SteamGameInfo
{
    public string AppId { get; set; } = string.Empty;
    public string Name { get; set; } = string.Empty;
    public string InstallDir { get; set; } = string.Empty;

    public string DisplayTitle => string.IsNullOrWhiteSpace(AppId)
        ? Name
        : $"{Name} ({AppId})";

    public override string ToString() => DisplayTitle;
}
