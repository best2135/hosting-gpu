#if UNITY_EDITOR
using System;
using System.Collections.Generic;
using System.IO;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using UnityEditor;
using UnityEngine;

namespace HostingGpu.Editor
{
    /// <summary>
    /// Unity Editor window for submitting batchmode builds/jobs to a hosting-gpu coordinator.
    /// Drop this script anywhere inside an Editor/ folder in your Unity project.
    /// Open via: Tools -> hosting-gpu -> Submit Job
    /// </summary>
    public sealed class HostingGpuSubmitter : EditorWindow
    {
        private const string PrefPrefix = "HostingGpuSubmitter_";
        private static readonly string[] ProjectFolders = { "Assets", "ProjectSettings", "Packages" };

        private string _coordinatorUrl = "http://127.0.0.1:7420";
        private string _jobName = "";
        private string _executeMethod = "BuildScript.PerformBuild";
        private string _buildTarget = "StandaloneLinux64";
        private string _unityVersion = "";
        private string _extraArgs = "";
        private bool _noGraphics;

        private bool _submitting;
        private string _statusMessage = "";
        private string _lastJobId = "";
        private string _lastJobUrl = "";
        private bool _lastError;

        [MenuItem("Tools/hosting-gpu/Submit Job")]
        public static void ShowWindow()
        {
            var window = GetWindow<HostingGpuSubmitter>("hosting-gpu");
            window.minSize = new Vector2(440f, 380f);
            window.Show();
        }

        private void OnEnable()
        {
            _coordinatorUrl = EditorPrefs.GetString(PrefPrefix + "Url", "http://127.0.0.1:7420");
            _executeMethod = EditorPrefs.GetString(PrefPrefix + "Method", "BuildScript.PerformBuild");
            _buildTarget = EditorPrefs.GetString(PrefPrefix + "Target", "StandaloneLinux64");
            _extraArgs = EditorPrefs.GetString(PrefPrefix + "ExtraArgs", "");
            _noGraphics = EditorPrefs.GetBool(PrefPrefix + "NoGraphics", false);
            if (string.IsNullOrWhiteSpace(_jobName))
            {
                _jobName = string.IsNullOrWhiteSpace(Application.productName)
                    ? "Unity Batch Job"
                    : Application.productName;
            }
            if (string.IsNullOrWhiteSpace(_unityVersion))
            {
                _unityVersion = Application.unityVersion;
            }
        }

        private void SavePrefs()
        {
            EditorPrefs.SetString(PrefPrefix + "Url", _coordinatorUrl.Trim());
            EditorPrefs.SetString(PrefPrefix + "Method", _executeMethod.Trim());
            EditorPrefs.SetString(PrefPrefix + "Target", _buildTarget.Trim());
            EditorPrefs.SetString(PrefPrefix + "ExtraArgs", _extraArgs.Trim());
            EditorPrefs.SetBool(PrefPrefix + "NoGraphics", _noGraphics);
        }

        private void OnGUI()
        {
            EditorGUILayout.Space(6f);
            EditorGUILayout.LabelField("hosting-gpu Unity Submitter", EditorStyles.boldLabel);
            EditorGUILayout.HelpBox(
                "Hashes and uploads Assets/, ProjectSettings/, and Packages/ (SHA-256 deduplicated), then dispatches Unity -batchmode on the farm.",
                MessageType.Info);

            EditorGUILayout.Space(6f);

            using (new EditorGUI.DisabledScope(_submitting))
            {
                _coordinatorUrl = EditorGUILayout.TextField("Coordinator URL", _coordinatorUrl);
                _jobName = EditorGUILayout.TextField("Job Name", _jobName);
                _executeMethod = EditorGUILayout.TextField("-executeMethod", _executeMethod);
                _buildTarget = EditorGUILayout.TextField("Build Target", _buildTarget);
                _unityVersion = EditorGUILayout.TextField("Unity Version", _unityVersion);
                _extraArgs = EditorGUILayout.TextField("Extra Args", _extraArgs);
                _noGraphics = EditorGUILayout.Toggle("Disable GPU (-nographics)", _noGraphics);

                EditorGUILayout.Space(10f);

                if (GUILayout.Button(_submitting ? "Submitting..." : "Submit Job to Farm", GUILayout.Height(32f)))
                {
                    SavePrefs();
                    SubmitJob();
                }
            }

            if (!string.IsNullOrEmpty(_statusMessage))
            {
                EditorGUILayout.Space(8f);
                EditorGUILayout.HelpBox(_statusMessage, _lastError ? MessageType.Error : MessageType.Info);
            }

            if (!string.IsNullOrEmpty(_lastJobUrl))
            {
                EditorGUILayout.Space(4f);
                using (new EditorGUILayout.HorizontalScope())
                {
                    EditorGUILayout.SelectableLabel(_lastJobUrl, EditorStyles.textField, GUILayout.Height(20f));
                    if (GUILayout.Button("Open", GUILayout.Width(64f)))
                    {
                        Application.OpenURL(_lastJobUrl);
                    }
                }
            }
        }

        private sealed class ProjectInput
        {
            public string FullPath;
            public string RelPath;
            public string Hash;
            public long SizeBytes;
        }

        private void SubmitJob()
        {
            var baseUrl = _coordinatorUrl.Trim().TrimEnd('/');
            var jobName = _jobName.Trim();
            var executeMethod = _executeMethod.Trim();
            var buildTarget = _buildTarget.Trim();
            var unityVersion = _unityVersion.Trim();

            if (string.IsNullOrEmpty(baseUrl))
            {
                SetError("Coordinator URL cannot be empty.");
                return;
            }
            if (string.IsNullOrEmpty(jobName))
            {
                SetError("Job Name cannot be empty.");
                return;
            }
            if (string.IsNullOrEmpty(executeMethod))
            {
                SetError("-executeMethod cannot be empty.");
                return;
            }

            _submitting = true;
            _lastError = false;
            _statusMessage = "Scanning project files...";
            _lastJobId = "";
            _lastJobUrl = "";

            try
            {
                AssetDatabase.SaveAssets();

                var projectRoot = Directory.GetParent(Application.dataPath)?.FullName
                    ?? throw new InvalidOperationException("Could not determine Unity project root.");

                var inputs = CollectAndHashInputs(projectRoot);
                if (inputs.Count == 0)
                {
                    throw new InvalidOperationException("No files found under Assets/, ProjectSettings/, or Packages/.");
                }

                var uniqueByHash = new Dictionary<string, ProjectInput>(StringComparer.Ordinal);
                foreach (var item in inputs)
                {
                    if (!uniqueByHash.ContainsKey(item.Hash))
                    {
                        uniqueByHash[item.Hash] = item;
                    }
                }

                using (var http = new HttpClient { Timeout = TimeSpan.FromMinutes(10) })
                {
                    EditorUtility.DisplayProgressBar("hosting-gpu", "Checking cached blobs...", 0.55f);
                    var missingHashes = CheckMissingBlobs(http, baseUrl, uniqueByHash.Keys);

                    var uploaded = 0;
                    for (var i = 0; i < missingHashes.Count; i++)
                    {
                        var hash = missingHashes[i];
                        if (!uniqueByHash.TryGetValue(hash, out var blob))
                        {
                            continue;
                        }

                        var progress = 0.55f + 0.38f * ((float)i / Math.Max(1, missingHashes.Count));
                        if (EditorUtility.DisplayCancelableProgressBar(
                                "hosting-gpu",
                                $"Uploading ({i + 1}/{missingHashes.Count}): {blob.RelPath}",
                                progress))
                        {
                            throw new OperationCanceledException("Upload cancelled by user.");
                        }

                        UploadBlob(http, baseUrl, blob);
                        uploaded++;
                    }

                    EditorUtility.DisplayProgressBar("hosting-gpu", "Creating Unity job...", 0.96f);
                    var payload = BuildCreateJobJson(
                        jobName,
                        executeMethod,
                        string.IsNullOrEmpty(buildTarget) ? null : buildTarget,
                        string.IsNullOrEmpty(unityVersion) ? null : unityVersion,
                        SplitArgs(_extraArgs),
                        _noGraphics,
                        inputs);

                    var responseJson = PostJson(http, $"{baseUrl}/api/jobs", payload);
                    var jobId = ExtractJsonString(responseJson, "id") ?? "";
                    _lastJobId = jobId;
                    _lastJobUrl = string.IsNullOrEmpty(jobId) ? $"{baseUrl}/jobs" : $"{baseUrl}/jobs/{jobId}";
                    _lastError = false;
                    _statusMessage = $"Job submitted ({inputs.Count} files, {uploaded} uploaded, {uniqueByHash.Count - uploaded} cached). ID: {jobId}";
                    Debug.Log($"[hosting-gpu] Submitted Unity job {jobId}: {_lastJobUrl}");
                }
            }
            catch (OperationCanceledException)
            {
                SetError("Submission cancelled.");
            }
            catch (Exception ex)
            {
                SetError(ex.Message);
                Debug.LogError($"[hosting-gpu] Submit failed: {ex}");
            }
            finally
            {
                EditorUtility.ClearProgressBar();
                _submitting = false;
                Repaint();
            }
        }

        private void SetError(string message)
        {
            _lastError = true;
            _statusMessage = message;
        }

        private static List<ProjectInput> CollectAndHashInputs(string projectRoot)
        {
            var files = new List<(string fullPath, string relPath)>();
            foreach (var folder in ProjectFolders)
            {
                var dir = Path.Combine(projectRoot, folder);
                if (!Directory.Exists(dir))
                {
                    continue;
                }

                foreach (var fullPath in Directory.EnumerateFiles(dir, "*", SearchOption.AllDirectories))
                {
                    var name = Path.GetFileName(fullPath);
                    if (name == ".DS_Store" || name == "Thumbs.db" || name.EndsWith(".tmp", StringComparison.OrdinalIgnoreCase))
                    {
                        continue;
                    }

                    var relPath = fullPath.Substring(projectRoot.Length).TrimStart(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar);
                    relPath = relPath.Replace('\\', '/');
                    if (relPath.Length == 0 || relPath.StartsWith("/") || relPath.Contains(".."))
                    {
                        continue;
                    }

                    files.Add((fullPath, relPath));
                }
            }

            var results = new List<ProjectInput>(files.Count);
            using (var sha = SHA256.Create())
            {
                for (var i = 0; i < files.Count; i++)
                {
                    var (fullPath, relPath) = files[i];
                    if (i % 10 == 0 || i == files.Count - 1)
                    {
                        var progress = 0.50f * ((float)(i + 1) / Math.Max(1, files.Count));
                        if (EditorUtility.DisplayCancelableProgressBar(
                                "hosting-gpu",
                                $"Hashing ({i + 1}/{files.Count}): {relPath}",
                                progress))
                        {
                            throw new OperationCanceledException("Hashing cancelled by user.");
                        }
                    }

                    using (var stream = File.OpenRead(fullPath))
                    {
                        var digest = sha.ComputeHash(stream);
                        results.Add(new ProjectInput
                        {
                            FullPath = fullPath,
                            RelPath = relPath,
                            Hash = BytesToHex(digest),
                            SizeBytes = stream.Length,
                        });
                    }
                }
            }

            return results;
        }

        private static List<string> CheckMissingBlobs(HttpClient http, string baseUrl, IEnumerable<string> hashes)
        {
            var sb = new StringBuilder();
            sb.Append("{\"hashes\":[");
            var first = true;
            foreach (var h in hashes)
            {
                if (!first) sb.Append(',');
                first = false;
                sb.Append('"').Append(EscapeJson(h)).Append('"');
            }
            sb.Append("]}");

            var response = PostJson(http, $"{baseUrl}/api/blobs/missing", sb.ToString());
            var missing = new List<string>();
            foreach (Match match in Regex.Matches(response, "\"([a-f0-9]{64})\""))
            {
                missing.Add(match.Groups[1].Value);
            }
            return missing;
        }

        private static void UploadBlob(HttpClient http, string baseUrl, ProjectInput item)
        {
            using (var fs = File.OpenRead(item.FullPath))
            using (var content = new StreamContent(fs))
            {
                content.Headers.ContentType = new MediaTypeHeaderValue("application/octet-stream");
                var url = $"{baseUrl}/api/blobs/{Uri.EscapeDataString(item.Hash)}";
                var resp = http.PutAsync(url, content).GetAwaiter().GetResult();
                if (!resp.IsSuccessStatusCode)
                {
                    var body = resp.Content.ReadAsStringAsync().GetAwaiter().GetResult();
                    throw new InvalidOperationException(
                        $"Blob upload failed ({(int)resp.StatusCode}) for {item.RelPath}: {body}");
                }
            }
        }

        private static string PostJson(HttpClient http, string url, string jsonBody)
        {
            using (var content = new StringContent(jsonBody, Encoding.UTF8, "application/json"))
            {
                var resp = http.PostAsync(url, content).GetAwaiter().GetResult();
                var body = resp.Content.ReadAsStringAsync().GetAwaiter().GetResult();
                if (!resp.IsSuccessStatusCode)
                {
                    throw new InvalidOperationException(
                        $"Request to {url} failed ({(int)resp.StatusCode}): {body}");
                }
                return body;
            }
        }

        private static string BuildCreateJobJson(
            string name,
            string executeMethod,
            string buildTarget,
            string engineVersion,
            List<string> extraArgs,
            bool noGraphics,
            List<ProjectInput> inputs)
        {
            var sb = new StringBuilder();
            sb.Append('{');
            sb.Append("\"name\":\"").Append(EscapeJson(name)).Append("\",");
            sb.Append("\"spec\":{");
            sb.Append("\"engine\":\"unity\",");
            sb.Append("\"project_dir\":\".\",");
            sb.Append("\"execute_method\":\"").Append(EscapeJson(executeMethod)).Append("\",");
            sb.Append("\"build_target\":").Append(buildTarget == null ? "null" : $"\"{EscapeJson(buildTarget)}\"").Append(',');
            sb.Append("\"engine_version\":").Append(engineVersion == null ? "null" : $"\"{EscapeJson(engineVersion)}\"").Append(',');
            sb.Append("\"extra_args\":[");
            for (var i = 0; i < extraArgs.Count; i++)
            {
                if (i > 0) sb.Append(',');
                sb.Append('"').Append(EscapeJson(extraArgs[i])).Append('"');
            }
            sb.Append("],\"no_graphics\":").Append(noGraphics ? "true" : "false");
            sb.Append("},");
            sb.Append("\"inputs\":[");
            for (var i = 0; i < inputs.Count; i++)
            {
                if (i > 0) sb.Append(',');
                var item = inputs[i];
                sb.Append("{\"rel_path\":\"").Append(EscapeJson(item.RelPath))
                    .Append("\",\"hash\":\"").Append(EscapeJson(item.Hash))
                    .Append("\",\"size_bytes\":").Append(item.SizeBytes).Append('}');
            }
            sb.Append("],\"target_hosts\":[]}");
            return sb.ToString();
        }

        private static List<string> SplitArgs(string raw)
        {
            var args = new List<string>();
            if (string.IsNullOrWhiteSpace(raw)) return args;

            var current = new StringBuilder();
            char? quote = null;
            foreach (var ch in raw)
            {
                if (quote.HasValue)
                {
                    if (ch == quote.Value)
                    {
                        quote = null;
                    }
                    else
                    {
                        current.Append(ch);
                    }
                }
                else if (ch == '"' || ch == '\'')
                {
                    quote = ch;
                }
                else if (char.IsWhiteSpace(ch))
                {
                    if (current.Length > 0)
                    {
                        args.Add(current.ToString());
                        current.Clear();
                    }
                }
                else
                {
                    current.Append(ch);
                }
            }
            if (current.Length > 0)
            {
                args.Add(current.ToString());
            }
            return args;
        }

        private static string BytesToHex(byte[] bytes)
        {
            var sb = new StringBuilder(bytes.Length * 2);
            foreach (var b in bytes)
            {
                sb.Append(b.ToString("x2"));
            }
            return sb.ToString();
        }

        private static string EscapeJson(string value)
        {
            return value
                .Replace("\\", "\\\\")
                .Replace("\"", "\\\"")
                .Replace("\r", "\\r")
                .Replace("\n", "\\n")
                .Replace("\t", "\\t");
        }

        private static string ExtractJsonString(string json, string key)
        {
            var match = Regex.Match(json, $"\"{Regex.Escape(key)}\"\\s*:\\s*\"([^\"]+)\"");
            return match.Success ? match.Groups[1].Value : null;
        }
    }
}
#endif
