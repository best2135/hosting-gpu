using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering;

public static class ScreenshotCapture
{
    private const int Width = 1920;
    private const int Height = 1080;

    public static void Run()
    {
        int exitCode = 0;
        try
        {
            int index = int.Parse(Environment.GetEnvironmentVariable("TASK_INDEX") ?? "0");
            int count = int.Parse(Environment.GetEnvironmentVariable("TASK_COUNT") ?? "1");
            if (count < 1 || index < 0 || index >= count)
                throw new InvalidOperationException("Invalid TASK_INDEX or TASK_COUNT.");

            string output = Environment.GetEnvironmentVariable("OUT_DIR");
            if (string.IsNullOrWhiteSpace(output))
                throw new InvalidOperationException("Set OUT_DIR to the screenshot output directory.");
            if (SystemInfo.graphicsDeviceType == GraphicsDeviceType.Null)
                throw new InvalidOperationException("Screenshots require a graphics device.");

            string[] scenes = EditorBuildSettings.scenes
                // Build settings keep deleted or moved scenes as stale entries.
                .Where(scene => scene.enabled && !string.IsNullOrWhiteSpace(scene.path) && File.Exists(scene.path))
                .Select(scene => scene.path)
                .Distinct(StringComparer.Ordinal)
                .ToArray();
            if (scenes.Length == 0)
            {
                scenes = AssetDatabase.FindAssets("t:Scene", new[] { "Assets" })
                    .Select(AssetDatabase.GUIDToAssetPath)
                    .OrderBy(path => path, StringComparer.Ordinal)
                    .ToArray();
            }

            if (scenes.Length == 0)
                throw new InvalidOperationException("No scenes found to capture.");

            var sceneNames = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            for (int i = 0; i < scenes.Length; i++)
            {
                string folder = UniqueName(Path.GetFileNameWithoutExtension(scenes[i]), sceneNames);
                if (i % count == index)
                    CaptureScene(scenes[i], Path.Combine(output, folder));
            }
        }
        catch (Exception error)
        {
            Debug.LogException(error);
            exitCode = 1;
        }
        EditorApplication.Exit(exitCode);
    }

    private static void CaptureScene(string path, string output)
    {
        var scene = EditorSceneManager.OpenScene(path, OpenSceneMode.Single);
        Camera[] cameras = scene.GetRootGameObjects()
            .SelectMany(root => root.GetComponentsInChildren<Camera>())
            .Where(camera => camera.isActiveAndEnabled)
            .ToArray();
        if (cameras.Length == 0 && Camera.main != null)
            cameras = new[] { Camera.main };

        if (cameras.Length == 0)
        {
            Debug.LogWarning($"No enabled cameras in {path}.");
            return;
        }

        Directory.CreateDirectory(output);
        var cameraNames = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (Camera camera in cameras)
        {
            string filename = UniqueName(camera.name, cameraNames) + ".png";
            CaptureCamera(camera, Path.Combine(output, filename));
        }
    }

    private static void CaptureCamera(Camera camera, string output)
    {
        RenderTexture previousTarget = camera.targetTexture;
        RenderTexture previousActive = RenderTexture.active;
        RenderTexture target = RenderTexture.GetTemporary(Width, Height, 24, RenderTextureFormat.ARGB32);
        Texture2D image = null;
        try
        {
            camera.targetTexture = target;
            camera.Render();
            RenderTexture.active = target;

            image = new Texture2D(Width, Height, TextureFormat.RGB24, false);
            image.ReadPixels(new Rect(0, 0, Width, Height), 0, 0, false);
            File.WriteAllBytes(output, image.EncodeToPNG());
        }
        finally
        {
            camera.targetTexture = previousTarget;
            RenderTexture.active = previousActive;
            RenderTexture.ReleaseTemporary(target);
            if (image != null)
                UnityEngine.Object.DestroyImmediate(image);
        }
    }

    private static string UniqueName(string raw, HashSet<string> used)
    {
        const string invalid = "<>:\"/\\|?*";
        string name = new string(raw.Select(c => char.IsControl(c) || invalid.Contains(c) ? '_' : c)
            .ToArray()).Trim().TrimEnd('.');
        if (name.Length == 0)
            name = "unnamed";
        string candidate = name;
        for (int suffix = 2; !used.Add(candidate); suffix++)
            candidate = $"{name}_{suffix}";
        return candidate;
    }
}
