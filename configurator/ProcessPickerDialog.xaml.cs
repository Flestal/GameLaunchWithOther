using System.Diagnostics;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;

namespace GameLaunchWithOther;

public partial class ProcessPickerDialog : Window
{
    private List<string> _allProcesses = new();
    public string? SelectedProcessExe { get; private set; }

    public ProcessPickerDialog()
    {
        InitializeComponent();
        LoadProcesses();
        FilterTextBox.Focus();
    }

    private void LoadProcesses()
    {
        var names = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (var proc in Process.GetProcesses())
        {
            try
            {
                if (!string.IsNullOrWhiteSpace(proc.ProcessName))
                {
                    names.Add($"{proc.ProcessName}.exe");
                }
            }
            catch { }
            finally
            {
                proc.Dispose();
            }
        }

        _allProcesses = names.OrderBy(n => n, StringComparer.OrdinalIgnoreCase).ToList();
        ApplyFilter();
    }

    private void ApplyFilter()
    {
        var filter = FilterTextBox.Text.Trim();
        var filtered = string.IsNullOrEmpty(filter)
            ? _allProcesses
            : _allProcesses.Where(p => p.Contains(filter, StringComparison.OrdinalIgnoreCase)).ToList();

        ProcessListBox.ItemsSource = filtered;
    }

    private void FilterTextBox_TextChanged(object sender, TextChangedEventArgs e) => ApplyFilter();

    private void RefreshButton_Click(object sender, RoutedEventArgs e) => LoadProcesses();

    private void ProcessListBox_MouseDoubleClick(object sender, MouseButtonEventArgs e) => ConfirmSelection();

    private void SelectButton_Click(object sender, RoutedEventArgs e) => ConfirmSelection();

    private void ConfirmSelection()
    {
        if (ProcessListBox.SelectedItem is string selected)
        {
            SelectedProcessExe = selected;
            DialogResult = true;
            Close();
        }
    }
}
