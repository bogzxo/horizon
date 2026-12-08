using System.Diagnostics;
using System.Reflection.Metadata;

using Horizon.Core;
using Horizon.Core.Components;

[assembly: MetadataUpdateHandler(typeof(Horizon.Engine.Bridge.HorizonHotReload))]

namespace Horizon.Engine.Bridge;

/// <summary>
/// Runtime <see cref="MetadataUpdateHandlerAttribute"/> handler for <c>Horizon.dll</c>.
/// Clears cached reflection metadata, walks live <see cref="Entity"/> / <see cref="GameComponent"/> trees on the
/// simulation thread to invoke <see cref="Entity.OnHotReload"/> / <see cref="GameComponent.OnHotReload"/>, and
/// notifies any connected <see cref="HorizonBridgeAgent"/>.
/// </summary>
public static class HorizonHotReload
{
    private static readonly Lock agentLock = new();
    private static readonly List<WeakReference<HorizonBridgeAgent>> agents = [];

    /// <summary>Raised when <see cref="ClearCache"/> runs after a metadata update.</summary>
    public static event Action<Type[]?>? CacheCleared;

    /// <summary>Raised when <see cref="UpdateApplication"/> runs after a metadata update.</summary>
    public static event Action<Type[]?>? ApplicationUpdated;

    internal static void RegisterAgent(HorizonBridgeAgent agent)
    {
        lock (agentLock)
        {
            PruneLocked();
            agents.Add(new WeakReference<HorizonBridgeAgent>(agent));
        }
    }

    internal static void UnregisterAgent(HorizonBridgeAgent agent)
    {
        lock (agentLock)
        {
            for (int i = agents.Count - 1; i >= 0; i--)
            {
                if (!agents[i].TryGetTarget(out HorizonBridgeAgent? target) || ReferenceEquals(target, agent))
                    agents.RemoveAt(i);
            }
        }
    }

    /// <summary>Invoked by the .NET runtime before <see cref="UpdateApplication"/> to clear cached reflection state.</summary>
    public static void ClearCache(Type[]? updatedTypes)
    {
        CacheCleared?.Invoke(updatedTypes);
    }

    /// <summary>
    /// Invoked by the .NET runtime after a metadata delta is applied. Walks live entities/components on the
    /// simulation thread and notifies connected bridge agents.
    /// </summary>
    public static void UpdateApplication(Type[]? updatedTypes)
    {
        long start = Stopwatch.GetTimestamp();
        ApplicationUpdated?.Invoke(updatedTypes);

        List<HorizonBridgeAgent> active = SnapshotAgents();
        string[] typeNames = FormatTypeNames(updatedTypes);

        if (active.Count > 0)
        {
            double elapsedMs = (Stopwatch.GetTimestamp() - start) * 1000.0 / Stopwatch.Frequency;
            for (int i = 0; i < active.Count; i++)
                active[i].NotifyHotReloadApplied(typeNames, elapsedMs);
            return;
        }

        if (GameEngine.Instance is { } engine)
            NotifyTree(engine);
    }

    /// <summary>Walks <paramref name="root"/> recursively, calling <c>OnHotReload</c> on live entities and components.</summary>
    public static void NotifyTree(Entity root)
    {
        ArgumentNullException.ThrowIfNull(root);
        if (root.IsDisposed)
            return;

        IReadOnlyList<IGameComponent> components = root.Components;
        for (int i = 0; i < components.Count; i++)
        {
            if (components[i] is GameComponent gc)
                gc.OnHotReload();
        }

        root.OnHotReload();

        IReadOnlyList<Entity> children = root.Children;
        for (int i = 0; i < children.Count; i++)
            NotifyTree(children[i]);

        if (root is Horizon.Engine.Components.SceneManager { CurrentInstance: { IsDisposed: false } activeScene })
            NotifyTree(activeScene);
    }

    private static string[] FormatTypeNames(Type[]? updatedTypes)
    {
        if (updatedTypes is null || updatedTypes.Length == 0)
            return [];

        var names = new string[updatedTypes.Length];
        for (int i = 0; i < updatedTypes.Length; i++)
            names[i] = updatedTypes[i].FullName ?? updatedTypes[i].Name;
        return names;
    }

    private static List<HorizonBridgeAgent> SnapshotAgents()
    {
        lock (agentLock)
        {
            PruneLocked();
            var list = new List<HorizonBridgeAgent>(agents.Count);
            for (int i = 0; i < agents.Count; i++)
            {
                if (agents[i].TryGetTarget(out HorizonBridgeAgent? target))
                    list.Add(target);
            }
            return list;
        }
    }

    private static void PruneLocked()
    {
        for (int i = agents.Count - 1; i >= 0; i--)
        {
            if (!agents[i].TryGetTarget(out _))
                agents.RemoveAt(i);
        }
    }
}
