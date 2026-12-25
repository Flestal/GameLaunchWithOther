using System.Collections.ObjectModel;
using System.Collections.Specialized;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Text.RegularExpressions;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Threading;
using GameLaunchWithOther.Models;
using GameLaunchWithOther.Services;
using Microsoft.Win32;

namespace GameLaunchWithOther;

public partial class MainWindow : Window
{
    private const string BaseWindowTitle = "GameLaunchWithOther - 스팀 동시 실행 설정기";

    private string _baseDir;
    private bool _isLoadingUi;
    private bool _isDirty;
    private bool _profileIdManuallyEdited;
    private string _currentSteamAppId = string.Empty;
    private string? _originalProfileId;
    private GameProfile? _selectedProfileItem;
    private SteamGameInfo? _selectedSteamGame;
    private List<string> _currentUnclosedNames = new();

    private readonly ObservableCollection<GameProfile> _profiles = new();
    private readonly ObservableCollection<CompanionApp> _companions = new();
    private List<SteamGameInfo> _steamGames = new();

    private readonly DispatcherTimer _copyResetTimer;

    public MainWindow()
    {
        InitializeComponent();

        _baseDir = Path.TrimEndingDirectorySeparator(AppContext.BaseDirectory);
        BaseDirTextBox.Text = _baseDir;

        ProfileListBox.ItemsSource = _profiles;
        CompanionsGrid.ItemsSource = _companions;
        _companions.CollectionChanged += Companions_CollectionChanged;

        _copyResetTimer = new DispatcherTimer { Interval = TimeSpan.FromSeconds(1.8) };
        _copyResetTimer.Tick += (_, _) =>
        {
            CopyLaunchOptionButton.Content = "복사";
            _copyResetTimer.Stop();
        };

        UpdateRunnerBanner();
        LoadSteamGames();
        ReloadProfiles();
        StartNewProfile();
    }

    private void UpdateRunnerBanner()
    {
        var runnerPath = Path.Combine(_baseDir, "runner.exe");
        MissingRunnerBanner.Visibility = File.Exists(runnerPath) ? Visibility.Collapsed : Visibility.Visible;
        UpdateLaunchOptionOutput();
    }

    private void LoadSteamGames()
    {
        _steamGames = SteamGameScanner.ScanInstalledGames();
        SteamGamesComboBox.ItemsSource = _steamGames;
        SetStatus(_steamGames.Count > 0
            ? $"스팀 설치 게임 {_steamGames.Count}개를 불러왔습니다."
            : "스팀 설치 게임을 찾지 못했습니다. 게임 이름을 직접 입력할 수 있습니다.");
    }

    private void ReloadProfiles(string? selectProfileId = null)
    {
        _isLoadingUi = true;
        int failedCount = 0;
        try
        {
            _profiles.Clear();
            var (loaded, failed) = ProfileStorage.LoadAllWithErrors(_baseDir);
            failedCount = failed;
            foreach (var profile in loaded)
            {
                _profiles.Add(profile);
            }

            if (!string.IsNullOrWhiteSpace(selectProfileId))
            {
                var match = _profiles.FirstOrDefault(p =>
                    p.ProfileId.Equals(selectProfileId, StringComparison.OrdinalIgnoreCase));
                if (match != null)
                {
                    ProfileListBox.SelectedItem = match;
                    _selectedProfileItem = match;
                }
            }
        }
        finally
        {
            _isLoadingUi = false;
        }

        if (failedCount > 0)
        {
            SetStatus($"주의: 읽지 못한 프로필 파일이 {failedCount}개 있습니다. profiles 폴더의 JSON 형식을 확인하세요.");
        }
    }

    private void StartNewProfile()
    {
        _isLoadingUi = true;
        try
        {
            ProfileListBox.SelectedItem = null;
            _selectedProfileItem = null;
            SteamGamesComboBox.SelectedItem = null;
            SteamGamesComboBox.Text = string.Empty;

            _originalProfileId = null;
            _currentSteamAppId = string.Empty;
            _selectedSteamGame = null;
            _profileIdManuallyEdited = false;

            GameNameTextBox.Text = string.Empty;
            ProfileIdTextBox.Text = string.Empty;
            HasOwnLauncherCheckBox.IsChecked = false;
            TargetProcessTextBox.Text = string.Empty;
            LaunchWhenTargetStartsCheckBox.IsChecked = false;
            WaitWhileLauncherAliveCheckBox.IsChecked = true;
            GraceSecondsTextBox.Text = "25";
            CloseGraceSecondsTextBox.Text = "5";
            ExistingOptionsTextBox.Text = string.Empty;

            _companions.Clear();
            OwnLauncherPanel.Visibility = Visibility.Collapsed;
            UpdateUnclosedHintBanner(null);
            UpdateEmptyDropHint();
            UpdateLaunchOptionOutput();
            SetDirty(false);
        }
        finally
        {
            _isLoadingUi = false;
        }
    }

    private void LoadProfileToEditor(GameProfile profile)
    {
        _isLoadingUi = true;
        try
        {
            _selectedProfileItem = profile;
            _originalProfileId = profile.ProfileId;
            _currentSteamAppId = profile.SteamAppId ?? string.Empty;
            _profileIdManuallyEdited = true;

            GameNameTextBox.Text = profile.GameName;
            ProfileIdTextBox.Text = profile.ProfileId;
            HasOwnLauncherCheckBox.IsChecked = profile.HasOwnLauncher;
            TargetProcessTextBox.Text = profile.TargetProcessName;
            LaunchWhenTargetStartsCheckBox.IsChecked = profile.LaunchCompanionsWhenTargetStarts;
            WaitWhileLauncherAliveCheckBox.IsChecked = profile.WaitWhileLauncherAlive;
            GraceSecondsTextBox.Text = (profile.LauncherGraceSeconds > 0 ? profile.LauncherGraceSeconds : 25).ToString();
            CloseGraceSecondsTextBox.Text = (profile.CloseGraceSeconds > 0 ? profile.CloseGraceSeconds : 5).ToString();

            // Existing launch options are intentionally NOT stored in JSON.
            ExistingOptionsTextBox.Text = string.Empty;

            var matchedGame = _steamGames.FirstOrDefault(g =>
                (!string.IsNullOrWhiteSpace(profile.SteamAppId) && g.AppId == profile.SteamAppId) ||
                g.Name.Equals(profile.GameName, StringComparison.OrdinalIgnoreCase));
            SteamGamesComboBox.SelectedItem = matchedGame;
            _selectedSteamGame = matchedGame;
            if (matchedGame == null)
                SteamGamesComboBox.Text = string.Empty;

            _companions.Clear();
            foreach (var c in profile.Companions)
            {
                _companions.Add(new CompanionApp
                {
                    Name = c.Name,
                    Path = c.Path,
                    Arguments = c.Arguments,
                    WorkingDirectory = c.WorkingDirectory,
                    ProcessName = c.ProcessName ?? string.Empty,
                    Enabled = c.Enabled,
                    CloseOnExit = c.CloseOnExit,
                    ForceTerminate = c.ForceTerminate,
                    SkipIfRunning = c.SkipIfRunning
                });
            }

            OwnLauncherPanel.Visibility = profile.HasOwnLauncher ? Visibility.Visible : Visibility.Collapsed;
            UpdateUnclosedHintBanner(profile.ProfileId);
            UpdateEmptyDropHint();
            UpdateLaunchOptionOutput();
            SetDirty(false);
        }
        finally
        {
            _isLoadingUi = false;
        }
    }

    private void SetDirty(bool dirty)
    {
        _isDirty = dirty;
        Title = dirty ? $"{BaseWindowTitle} *" : BaseWindowTitle;
    }

    private void MarkDirtyIfInteractive()
    {
        if (!_isLoadingUi)
            SetDirty(true);
    }

    private void Companions_CollectionChanged(object? sender, NotifyCollectionChangedEventArgs e)
    {
        if (e.OldItems != null)
        {
            foreach (CompanionApp item in e.OldItems)
                item.PropertyChanged -= Companion_PropertyChanged;
        }
        if (e.NewItems != null)
        {
            foreach (CompanionApp item in e.NewItems)
                item.PropertyChanged += Companion_PropertyChanged;
        }
        UpdateEmptyDropHint();
        MarkDirtyIfInteractive();
    }

    private void Companion_PropertyChanged(object? sender, PropertyChangedEventArgs e)
    {
        MarkDirtyIfInteractive();
    }

    /// <summary>
    /// If there are unsaved edits, asks the user whether to save, discard, or cancel navigation.
    /// Returns true if safe to proceed, false if the user cancelled or saving failed.
    /// </summary>
    private bool ConfirmUnsavedChanges()
    {
        if (!_isDirty)
            return true;

        var res = MessageBox.Show(
            this,
            "저장하지 않은 변경 사항이 있습니다.\n이동하기 전에 저장하시겠습니까?",
            "저장하지 않은 변경 사항",
            MessageBoxButton.YesNoCancel,
            MessageBoxImage.Warning);

        if (res == MessageBoxResult.Cancel)
            return false;

        if (res == MessageBoxResult.Yes)
            return SaveCurrentProfile();

        return true;
    }

    private void UpdateEmptyDropHint()
    {
        EmptyDropHint.Visibility = _companions.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
    }

    private void UpdateUnclosedHintBanner(string? profileId)
    {
        _currentUnclosedNames.Clear();
        if (string.IsNullOrWhiteSpace(profileId))
        {
            UnclosedHintBanner.Visibility = Visibility.Collapsed;
            QuickExitHintBanner.Visibility = Visibility.Collapsed;
            return;
        }

        var hints = ProfileStorage.LoadProfileHints(_baseDir);
        if (!hints.TryGetValue(profileId, out var info) || info.IsEmpty)
        {
            UnclosedHintBanner.Visibility = Visibility.Collapsed;
            QuickExitHintBanner.Visibility = Visibility.Collapsed;
            return;
        }

        // Quick-exit hint (relevant only while Own Launcher is unchecked)
        QuickExitHintBanner.Visibility = (info.QuickExit && HasOwnLauncherCheckBox.IsChecked != true)
            ? Visibility.Visible
            : Visibility.Collapsed;

        var stillDisabled = info.UnclosedNoForce.Where(n =>
            _companions.Any(c =>
                c.Name.Equals(n, StringComparison.OrdinalIgnoreCase) && !c.ForceTerminate)).ToList();

        var lines = new List<string>();
        if (info.TerminateFailed.Count > 0)
        {
            var failedNames = string.Join(", ", info.TerminateFailed);
            lines.Add($"지난 실행에서 '{failedNames}'을(를) 종료하지 못했습니다(권한 부족). 관리자 권한 앱은 일반 권한 러너로 닫을 수 없습니다.");
        }

        if (stillDisabled.Count > 0)
        {
            _currentUnclosedNames = stillDisabled;
            var unclosedNames = string.Join(", ", stillDisabled);
            lines.Add($"지난 실행에서 '{unclosedNames}'이(가) 정상 종료(WM_CLOSE)로 닫히지 않았습니다. 트레이 상주 앱이라면 '강제 종료'를 켜보세요.");
        }

        if (lines.Count > 0)
        {
            UnclosedHintTextBlock.Text = string.Join("\n", lines);
            EnableForceForUnclosedButton.Visibility = stillDisabled.Count > 0
                ? Visibility.Visible
                : Visibility.Collapsed;
            UnclosedHintBanner.Visibility = Visibility.Visible;
            return;
        }

        UnclosedHintBanner.Visibility = Visibility.Collapsed;
    }

    private static readonly Regex CommandTokenRegex = new(
        "%command%",
        RegexOptions.IgnoreCase | RegexOptions.Compiled);

    private static readonly Regex RunnerPrefixRegex = new(
        @"(?:""[^""]*runner\.exe""|[^\s""]*runner\.exe)\s+(?:""[^""]*""|\S+)",
        RegexOptions.IgnoreCase | RegexOptions.Compiled);

    private void UpdateLaunchOptionOutput()
    {
        var runnerPath = Path.Combine(_baseDir, "runner.exe");
        var sanitizedId = ProfileStorage.SanitizeProfileId(ProfileIdTextBox.Text);
        if (string.IsNullOrWhiteSpace(sanitizedId))
            sanitizedId = "<프로필ID>";

        var rawExisting = ExistingOptionsTextBox.Text.Trim();
        var match = CommandTokenRegex.Match(rawExisting);
        var runnerStripped = false;

        string cmd;
        if (match.Success)
        {
            var beforeRaw = rawExisting[..match.Index].Trim();
            var before = beforeRaw;
            if (RunnerPrefixRegex.IsMatch(beforeRaw))
            {
                before = Regex.Replace(RunnerPrefixRegex.Replace(beforeRaw, " "), @"\s+", " ").Trim();
                runnerStripped = true;
            }

            var afterRaw = rawExisting[(match.Index + match.Length)..];
            var after = Regex.Replace(CommandTokenRegex.Replace(afterRaw, " "), @"\s+", " ").Trim();

            cmd = $"\"{runnerPath}\" \"{sanitizedId}\"";
            if (!string.IsNullOrWhiteSpace(before))
                cmd += $" {before}";
            cmd += " %command%";
            if (!string.IsNullOrWhiteSpace(after))
                cmd += $" {after}";

            CommandDuplicateWarningTextBlock.Text = runnerStripped
                ? "기존 실행 옵션에 포함된 runner.exe 호출과 %command% 중복을 자동으로 정리했습니다."
                : "기존 실행 옵션의 %command%를 기준으로 앞·뒤 옵션을 제자리에 합쳤습니다.";
            CommandDuplicateWarningTextBlock.Visibility = Visibility.Visible;
        }
        else
        {
            var cleaned = rawExisting;
            if (RunnerPrefixRegex.IsMatch(cleaned))
            {
                cleaned = Regex.Replace(RunnerPrefixRegex.Replace(cleaned, " "), @"\s+", " ").Trim();
                runnerStripped = true;
            }

            cmd = $"\"{runnerPath}\" \"{sanitizedId}\" %command%";
            if (!string.IsNullOrWhiteSpace(cleaned))
                cmd += $" {cleaned}";

            if (runnerStripped)
            {
                CommandDuplicateWarningTextBlock.Text = "기존 실행 옵션에 포함된 runner.exe 호출을 자동으로 제거했습니다.";
                CommandDuplicateWarningTextBlock.Visibility = Visibility.Visible;
            }
            else
            {
                CommandDuplicateWarningTextBlock.Visibility = Visibility.Collapsed;
            }
        }

        LaunchOptionOutputTextBox.Text = cmd;
    }

    private void SetStatus(string text)
    {
        StatusTextBlock.Text = text;
    }

    private void AddFilesAsCompanions(IEnumerable<string> paths)
    {
        int added = 0;
        bool hasNonDirectExe = false;
        foreach (var rawPath in paths)
        {
            if (string.IsNullOrWhiteSpace(rawPath) || !File.Exists(rawPath))
                continue;

            var app = ShortcutResolver.CreateFromDroppedPath(rawPath);
            if (_companions.Any(c =>
                    c.Path.Equals(app.Path, StringComparison.OrdinalIgnoreCase) &&
                    c.Arguments.Trim().Equals(app.Arguments.Trim(), StringComparison.OrdinalIgnoreCase)))
                continue;

            var ext = Path.GetExtension(app.Path);
            if (!ext.Equals(".exe", StringComparison.OrdinalIgnoreCase))
                hasNonDirectExe = true;

            _companions.Add(app);
            added++;
        }

        if (added > 0)
        {
            SetStatus(hasNonDirectExe
                ? $"보조 프로그램 {added}개 추가됨 (참고: .bat/.cmd 또는 대상 경로를 못 읽은 바로가기/스토어 앱은 자동 종료가 안 될 수 있습니다.)"
                : $"보조 프로그램 {added}개를 추가했습니다.");
        }
    }

    private bool SaveCurrentProfile()
    {
        CompanionsGrid.CommitEdit(DataGridEditingUnit.Cell, true);
        CompanionsGrid.CommitEdit(DataGridEditingUnit.Row, true);

        var gameName = GameNameTextBox.Text.Trim();
        var profileId = ProfileStorage.SanitizeProfileId(ProfileIdTextBox.Text);

        if (string.IsNullOrWhiteSpace(profileId) && !string.IsNullOrWhiteSpace(gameName))
        {
            profileId = ProfileStorage.SanitizeProfileId(gameName);
            ProfileIdTextBox.Text = profileId;
        }

        if (string.IsNullOrWhiteSpace(profileId))
        {
            MessageBox.Show(this, "연결할 게임 이름 또는 프로필 ID를 입력해 주세요.", "저장 오류", MessageBoxButton.OK, MessageBoxImage.Warning);
            GameNameTextBox.Focus();
            return false;
        }

        if (string.IsNullOrWhiteSpace(gameName))
            gameName = profileId;

        if (HasOwnLauncherCheckBox.IsChecked == true && string.IsNullOrWhiteSpace(TargetProcessTextBox.Text))
        {
            var confirmEmptyTarget = MessageBox.Show(
                this,
                "자체 런처 사용에 체크했지만 '본게임 프로세스명'이 비어 있습니다.\n이 상태에서는 게임 종료 시 보조 프로그램이 자동으로 닫히지 않습니다.\n\n이대로 저장하시겠습니까?",
                "본게임 프로세스명 미입력",
                MessageBoxButton.YesNo,
                MessageBoxImage.Warning);
            if (confirmEmptyTarget != MessageBoxResult.Yes)
            {
                TargetProcessTextBox.Focus();
                return false;
            }
        }

        if (!int.TryParse(GraceSecondsTextBox.Text.Trim(), out int graceSec) || graceSec < 3)
            graceSec = 25;
        if (!int.TryParse(CloseGraceSecondsTextBox.Text.Trim(), out int closeGraceSec) || closeGraceSec < 1)
            closeGraceSec = 5;

        var profile = new GameProfile
        {
            Version = 1,
            ProfileId = profileId,
            GameName = gameName,
            SteamAppId = _currentSteamAppId,
            HasOwnLauncher = HasOwnLauncherCheckBox.IsChecked == true,
            TargetProcessName = TargetProcessTextBox.Text.Trim(),
            LaunchCompanionsWhenTargetStarts = LaunchWhenTargetStartsCheckBox.IsChecked == true,
            WaitWhileLauncherAlive = WaitWhileLauncherAliveCheckBox.IsChecked == true,
            LauncherGraceSeconds = Math.Clamp(graceSec, 3, 600),
            CloseGraceSeconds = Math.Clamp(closeGraceSec, 1, 60),
            Companions = _companions.ToList()
        };

        var oldProfileId = _originalProfileId;
        var isRenaming = !string.IsNullOrWhiteSpace(oldProfileId) &&
            !oldProfileId.Equals(profile.ProfileId, StringComparison.OrdinalIgnoreCase);
        var isNewProfile = string.IsNullOrWhiteSpace(oldProfileId);

        var targetPath = ProfileStorage.GetProfilePath(_baseDir, profile.ProfileId);
        if ((isNewProfile || isRenaming) && File.Exists(targetPath))
        {
            var confirm = MessageBox.Show(
                this,
                $"이미 '{profile.ProfileId}' 프로필이 존재합니다.\n기존 프로필을 덮어쓰시겠습니까?",
                "덮어쓰기 확인",
                MessageBoxButton.YesNo,
                MessageBoxImage.Warning);
            if (confirm != MessageBoxResult.Yes)
                return false;
        }

        try
        {
            // Save the new/updated profile FIRST before deleting any renamed old file so a save error never loses data.
            var savedPath = ProfileStorage.Save(_baseDir, profile);

            if (isRenaming && !string.IsNullOrWhiteSpace(oldProfileId))
            {
                try
                {
                    ProfileStorage.Delete(_baseDir, oldProfileId);
                }
                catch
                {
                    // Non-fatal: new profile is already safely saved
                }
            }

            _originalProfileId = profile.ProfileId;
            ReloadProfiles(profile.ProfileId);
            UpdateUnclosedHintBanner(profile.ProfileId);
            UpdateLaunchOptionOutput();
            SetDirty(false);

            if (isRenaming)
            {
                SetStatus($"프로필 ID 변경 저장 완료 ({oldProfileId} → {profile.ProfileId}) - 스팀 실행 옵션을 다시 복사해 적용하세요.");
                MessageBox.Show(
                    this,
                    $"프로필 ID가 '{oldProfileId}'에서 '{profile.ProfileId}'(으)로 변경되었습니다.\n\n" +
                    "스팀 게임 속성 → 일반 → 실행 옵션에 새 실행 옵션을 다시 복사해 붙여넣어 주세요.\n\n" +
                    "※ 기존 스팀 실행 옵션(-dx11, -popupwindow 등)은 프로필에 저장되지 않으므로,\n" +
                    "기존 옵션을 쓰고 있었다면 '기존 실행 옵션' 칸에 먼저 입력한 뒤 복사하거나\n" +
                    "스팀 실행 옵션에서 프로필 ID 부분만 직접 수정해 주세요.",
                    "스팀 실행 옵션 업데이트 필요",
                    MessageBoxButton.OK,
                    MessageBoxImage.Information);
            }
            else
            {
                SetStatus($"저장 완료: {savedPath}");
            }

            return true;
        }
        catch (Exception ex)
        {
            MessageBox.Show(this, $"프로필 저장 중 오류가 발생했습니다.\n{ex.Message}", "저장 오류", MessageBoxButton.OK, MessageBoxImage.Error);
            return false;
        }
    }

    // --- Event Handlers ---

    private void Window_Closing(object sender, CancelEventArgs e)
    {
        if (!ConfirmUnsavedChanges())
        {
            e.Cancel = true;
        }
    }

    private void EditorField_Changed(object sender, RoutedEventArgs e)
    {
        MarkDirtyIfInteractive();
    }

    private void Window_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.S && (Keyboard.Modifiers & ModifierKeys.Control) == ModifierKeys.Control)
        {
            SaveCurrentProfile();
            e.Handled = true;
        }
    }

    private void ChangeBaseDirButton_Click(object sender, RoutedEventArgs e)
    {
        if (!ConfirmUnsavedChanges())
            return;

        var dialog = new OpenFolderDialog
        {
            Title = "runner.exe 및 profiles 폴더를 둘 위치 선택",
            InitialDirectory = Directory.Exists(_baseDir) ? _baseDir : AppContext.BaseDirectory
        };

        if (dialog.ShowDialog(this) == true && !string.IsNullOrWhiteSpace(dialog.FolderName))
        {
            _baseDir = Path.TrimEndingDirectorySeparator(dialog.FolderName);
            BaseDirTextBox.Text = _baseDir;
            UpdateRunnerBanner();
            ReloadProfiles();
            StartNewProfile();
            SetStatus($"작업 폴더 변경됨: {_baseDir}");
        }
    }

    private void OpenBaseDirButton_Click(object sender, RoutedEventArgs e)
    {
        if (Directory.Exists(_baseDir))
        {
            Process.Start(new ProcessStartInfo("explorer.exe", _baseDir) { UseShellExecute = true });
        }
    }

    private void CopyRunnerButton_Click(object sender, RoutedEventArgs e)
    {
        var candidates = new[]
        {
            Path.Combine(AppContext.BaseDirectory, "runner.exe"),
            Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "..", "..", "..", "runner", "target", "release", "runner.exe"))
        };

        var source = candidates.FirstOrDefault(File.Exists);
        if (source == null)
        {
            var pick = new OpenFileDialog
            {
                Title = "복사할 runner.exe 선택",
                Filter = "실행 파일 (*.exe)|*.exe"
            };
            if (pick.ShowDialog(this) != true)
                return;
            source = pick.FileName;
        }

        try
        {
            var dest = Path.Combine(_baseDir, "runner.exe");
            File.Copy(source, dest, overwrite: true);
            UpdateRunnerBanner();
            SetStatus($"runner.exe 복사 완료: {dest}");
        }
        catch (Exception ex)
        {
            MessageBox.Show(this, $"runner.exe 복사 실패:\n{ex.Message}", "오류", MessageBoxButton.OK, MessageBoxImage.Error);
        }
    }

    private void ProfileListBox_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_isLoadingUi) return;
        if (ProfileListBox.SelectedItem is not GameProfile profile)
            return;
        if (ReferenceEquals(profile, _selectedProfileItem))
            return;

        if (!ConfirmUnsavedChanges())
        {
            _isLoadingUi = true;
            ProfileListBox.SelectedItem = _selectedProfileItem;
            _isLoadingUi = false;
            return;
        }

        // ConfirmUnsavedChanges() may have called SaveCurrentProfile() -> ReloadProfiles(),
        // which rebuilds `_profiles` and re-selects the saved item. Re-resolve `profile`
        // from the refreshed collection and sync ListBox selection to match the editor.
        profile = _profiles.FirstOrDefault(p =>
            p.ProfileId.Equals(profile.ProfileId, StringComparison.OrdinalIgnoreCase)) ?? profile;
        _isLoadingUi = true;
        ProfileListBox.SelectedItem = profile;
        _isLoadingUi = false;

        LoadProfileToEditor(profile);
        SetStatus($"프로필 불러옴: {profile.GameName}");
    }

    private void NewProfileButton_Click(object sender, RoutedEventArgs e)
    {
        if (!ConfirmUnsavedChanges())
            return;

        StartNewProfile();
        GameNameTextBox.Focus();
        SetStatus("새 프로필 작성 중");
    }

    private void DeleteProfileButton_Click(object sender, RoutedEventArgs e)
    {
        if (ProfileListBox.SelectedItem is not GameProfile profile)
            return;

        var res = MessageBox.Show(
            this,
            $"'{profile.GameName}' ({profile.ProfileId}.json) 프로필을 삭제하시겠습니까?",
            "프로필 삭제",
            MessageBoxButton.YesNo,
            MessageBoxImage.Question);

        if (res != MessageBoxResult.Yes)
            return;

        ProfileStorage.Delete(_baseDir, profile.ProfileId);
        ReloadProfiles();
        StartNewProfile();
        SetStatus($"프로필 삭제됨: {profile.ProfileId}");
    }

    private void SteamGamesComboBox_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_isLoadingUi) return;
        if (SteamGamesComboBox.SelectedItem is not SteamGameInfo game)
            return;

        // Guard against accidentally overwriting an already-saved profile with a different game.
        if (!string.IsNullOrWhiteSpace(_originalProfileId))
        {
            var isSameGame =
                (!string.IsNullOrWhiteSpace(_currentSteamAppId) &&
                 _currentSteamAppId.Equals(game.AppId, StringComparison.OrdinalIgnoreCase)) ||
                GameNameTextBox.Text.Trim().Equals(game.Name, StringComparison.OrdinalIgnoreCase);

            if (!isSameGame)
            {
                var currentLabel = string.IsNullOrWhiteSpace(GameNameTextBox.Text)
                    ? _originalProfileId
                    : GameNameTextBox.Text.Trim();

                var choice = MessageBox.Show(
                    this,
                    $"현재 '{currentLabel}' ({_originalProfileId}.json) 프로필을 편집 중입니다.\n" +
                    $"'{game.Name}'용 새 프로필로 전환할까요?\n\n" +
                    "• 예: 새 프로필로 전환 (기존 프로필 유지)\n" +
                    "• 아니오: 현재 프로필의 게임 정보만 변경\n" +
                    "• 취소: 선택 되돌리기",
                    "게임 변경 확인",
                    MessageBoxButton.YesNoCancel,
                    MessageBoxImage.Question);

                if (choice == MessageBoxResult.Cancel)
                {
                    _isLoadingUi = true;
                    SteamGamesComboBox.SelectedItem = _selectedSteamGame;
                    if (_selectedSteamGame == null)
                        SteamGamesComboBox.Text = string.Empty;
                    _isLoadingUi = false;
                    return;
                }

                if (choice == MessageBoxResult.Yes)
                {
                    if (!ConfirmUnsavedChanges())
                    {
                        _isLoadingUi = true;
                        SteamGamesComboBox.SelectedItem = _selectedSteamGame;
                        if (_selectedSteamGame == null)
                            SteamGamesComboBox.Text = string.Empty;
                        _isLoadingUi = false;
                        return;
                    }

                    var sanitized = ProfileStorage.SanitizeProfileId(game.Name);
                    var existingProfile = _profiles.FirstOrDefault(p =>
                        (!string.IsNullOrWhiteSpace(p.SteamAppId) && p.SteamAppId == game.AppId) ||
                        p.ProfileId.Equals(sanitized, StringComparison.OrdinalIgnoreCase));

                    if (existingProfile != null)
                    {
                        _isLoadingUi = true;
                        ProfileListBox.SelectedItem = existingProfile;
                        _isLoadingUi = false;
                        LoadProfileToEditor(existingProfile);
                        SetStatus($"기존 '{existingProfile.GameName}' 프로필을 불러왔습니다.");
                        return;
                    }

                    StartNewProfile();
                    _isLoadingUi = true;
                    SteamGamesComboBox.SelectedItem = game;
                    _selectedSteamGame = game;
                    _currentSteamAppId = game.AppId;
                    GameNameTextBox.Text = game.Name;
                    ProfileIdTextBox.Text = sanitized;
                    _isLoadingUi = false;
                    UpdateLaunchOptionOutput();
                    SetDirty(true);
                    SetStatus($"새 프로필 작성 중: {game.Name}");
                    return;
                }
            }
        }

        _selectedSteamGame = game;
        _currentSteamAppId = game.AppId;
        GameNameTextBox.Text = game.Name;
        if (!_profileIdManuallyEdited || string.IsNullOrWhiteSpace(ProfileIdTextBox.Text))
        {
            _isLoadingUi = true;
            ProfileIdTextBox.Text = ProfileStorage.SanitizeProfileId(game.Name);
            _isLoadingUi = false;
            UpdateLaunchOptionOutput();
        }
    }

    private void RefreshSteamGamesButton_Click(object sender, RoutedEventArgs e)
    {
        LoadSteamGames();
    }

    private void GameNameTextBox_TextChanged(object sender, TextChangedEventArgs e)
    {
        if (_isLoadingUi) return;
        MarkDirtyIfInteractive();
        if (!_profileIdManuallyEdited)
        {
            _isLoadingUi = true;
            ProfileIdTextBox.Text = ProfileStorage.SanitizeProfileId(GameNameTextBox.Text);
            _isLoadingUi = false;
            UpdateLaunchOptionOutput();
        }
    }

    private void ProfileIdTextBox_TextChanged(object sender, TextChangedEventArgs e)
    {
        if (_isLoadingUi) return;
        MarkDirtyIfInteractive();
        _profileIdManuallyEdited = !string.IsNullOrWhiteSpace(ProfileIdTextBox.Text);
        UpdateLaunchOptionOutput();
    }

    private void CompanionDropZone_PreviewDragOver(object sender, DragEventArgs e)
    {
        if (e.Data.GetDataPresent(DataFormats.FileDrop))
        {
            e.Effects = DragDropEffects.Copy;
            e.Handled = true;
        }
        else
        {
            e.Effects = DragDropEffects.None;
        }
    }

    private void CompanionDropZone_Drop(object sender, DragEventArgs e)
    {
        if (e.Data.GetDataPresent(DataFormats.FileDrop) &&
            e.Data.GetData(DataFormats.FileDrop) is string[] files)
        {
            AddFilesAsCompanions(files);
            e.Handled = true;
        }
    }

    private void AddCompanionButton_Click(object sender, RoutedEventArgs e)
    {
        var dialog = new OpenFileDialog
        {
            Title = "동시 실행할 프로그램 선택",
            Filter = "실행 파일 및 바로가기 (*.exe;*.lnk;*.bat;*.cmd)|*.exe;*.lnk;*.bat;*.cmd|모든 파일 (*.*)|*.*",
            Multiselect = true
        };

        if (dialog.ShowDialog(this) == true)
        {
            AddFilesAsCompanions(dialog.FileNames);
        }
    }

    private void RemoveCompanionButton_Click(object sender, RoutedEventArgs e)
    {
        var selected = CompanionsGrid.SelectedItems.Cast<CompanionApp>().ToList();
        if (selected.Count == 0)
            return;

        foreach (var item in selected)
            _companions.Remove(item);

        SetStatus($"보조 프로그램 {selected.Count}개를 제거했습니다.");
    }

    private void EnableForceForUnclosedButton_Click(object sender, RoutedEventArgs e)
    {
        int updated = 0;
        foreach (var name in _currentUnclosedNames)
        {
            foreach (var app in _companions.Where(c => c.Name.Equals(name, StringComparison.OrdinalIgnoreCase)))
            {
                app.ForceTerminate = true;
                updated++;
            }
        }

        var profileId = ProfileStorage.SanitizeProfileId(ProfileIdTextBox.Text);
        if (!string.IsNullOrWhiteSpace(profileId))
            ProfileStorage.ClearUnclosedHint(_baseDir, profileId);

        UnclosedHintBanner.Visibility = Visibility.Collapsed;
        _currentUnclosedNames.Clear();

        if (updated > 0)
        {
            SaveCurrentProfile();
            SetStatus($"미종료 앱 {updated}개에 '강제 종료'를 켜고 저장했습니다.");
        }
    }

    private void DismissUnclosedHintButton_Click(object sender, RoutedEventArgs e)
    {
        var profileId = ProfileStorage.SanitizeProfileId(ProfileIdTextBox.Text);
        if (!string.IsNullOrWhiteSpace(profileId))
            ProfileStorage.ClearUnclosedHint(_baseDir, profileId);

        UnclosedHintBanner.Visibility = Visibility.Collapsed;
        _currentUnclosedNames.Clear();
    }

    private void EnableOwnLauncherFromHintButton_Click(object sender, RoutedEventArgs e)
    {
        HasOwnLauncherCheckBox.IsChecked = true;
        var profileId = ProfileStorage.SanitizeProfileId(ProfileIdTextBox.Text);
        if (!string.IsNullOrWhiteSpace(profileId))
            ProfileStorage.ClearQuickExitHint(_baseDir, profileId);

        QuickExitHintBanner.Visibility = Visibility.Collapsed;
        TargetProcessTextBox.Focus();
        SetStatus("자체 런처 모드를 켰습니다. 본게임 프로세스명을 입력한 뒤 저장(Ctrl+S)하세요.");
    }

    private void DismissQuickExitHintButton_Click(object sender, RoutedEventArgs e)
    {
        var profileId = ProfileStorage.SanitizeProfileId(ProfileIdTextBox.Text);
        if (!string.IsNullOrWhiteSpace(profileId))
            ProfileStorage.ClearQuickExitHint(_baseDir, profileId);

        QuickExitHintBanner.Visibility = Visibility.Collapsed;
    }

    private void HasOwnLauncherCheckBox_Changed(object sender, RoutedEventArgs e)
    {
        if (OwnLauncherPanel == null) return;
        OwnLauncherPanel.Visibility = HasOwnLauncherCheckBox.IsChecked == true
            ? Visibility.Visible
            : Visibility.Collapsed;
        MarkDirtyIfInteractive();
    }

    private void PickRunningProcessButton_Click(object sender, RoutedEventArgs e)
    {
        var dialog = new ProcessPickerDialog { Owner = this };
        if (dialog.ShowDialog() == true && !string.IsNullOrWhiteSpace(dialog.SelectedProcessExe))
        {
            TargetProcessTextBox.Text = dialog.SelectedProcessExe;
        }
    }

    private void PickTargetExeButton_Click(object sender, RoutedEventArgs e)
    {
        var dialog = new OpenFileDialog
        {
            Title = "본게임 실행 파일(.exe) 선택",
            Filter = "실행 파일 (*.exe)|*.exe"
        };

        if (SteamGamesComboBox.SelectedItem is SteamGameInfo game && Directory.Exists(game.InstallDir))
        {
            dialog.InitialDirectory = game.InstallDir;
        }

        if (dialog.ShowDialog(this) == true)
        {
            TargetProcessTextBox.Text = Path.GetFileName(dialog.FileName);
        }
    }

    private void ExistingOptionsTextBox_TextChanged(object sender, TextChangedEventArgs e)
    {
        UpdateLaunchOptionOutput();
    }

    private void CopyLaunchOptionButton_Click(object sender, RoutedEventArgs e)
    {
        var profileId = ProfileStorage.SanitizeProfileId(ProfileIdTextBox.Text);
        if (string.IsNullOrWhiteSpace(profileId))
        {
            MessageBox.Show(
                this,
                "먼저 연결할 게임 이름 또는 프로필 ID를 입력하고 저장해 주세요.",
                "복사할 수 없음",
                MessageBoxButton.OK,
                MessageBoxImage.Warning);
            GameNameTextBox.Focus();
            return;
        }

        var profilePath = ProfileStorage.GetProfilePath(_baseDir, profileId);
        if (_isDirty || !File.Exists(profilePath))
        {
            var res = MessageBox.Show(
                this,
                "현재 프로필이 아직 저장되지 않았습니다.\n저장하지 않고 복사하면 스팀에서 실행할 때 보조 프로그램이 동작하지 않거나 이전 설정으로 실행됩니다.\n\n저장 후 복사하시겠습니까?",
                "저장 확인",
                MessageBoxButton.YesNoCancel,
                MessageBoxImage.Question);

            if (res == MessageBoxResult.Cancel)
                return;

            if (res == MessageBoxResult.Yes && !SaveCurrentProfile())
                return;
        }

        var text = LaunchOptionOutputTextBox.Text;
        if (string.IsNullOrWhiteSpace(text))
            return;

        try
        {
            Clipboard.SetText(text);
            CopyLaunchOptionButton.Content = "복사됨!";
            _copyResetTimer.Stop();
            _copyResetTimer.Start();
            SetStatus(string.IsNullOrWhiteSpace(ExistingOptionsTextBox.Text)
                ? "스팀 실행 옵션을 복사했습니다. (기존에 쓰던 실행 옵션이 있다면 위 칸에 입력해 함께 복사하세요.)"
                : "스팀 실행 옵션을 클립보드에 복사했습니다.");
        }
        catch (Exception ex)
        {
            MessageBox.Show(this, $"클립보드 복사 실패:\n{ex.Message}", "오류", MessageBoxButton.OK, MessageBoxImage.Error);
        }
    }

    private void SaveProfileButton_Click(object sender, RoutedEventArgs e)
    {
        SaveCurrentProfile();
    }
}
