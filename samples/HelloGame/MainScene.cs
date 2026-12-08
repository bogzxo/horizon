using System.Numerics;

using Horizon.Engine;
using Horizon.Input;
using Horizon.Rendering;
using Horizon.Rendering.Lighting;
using Horizon.UI.Components;

namespace HelloGame;

/// <summary>
/// A minimal 2D game built on Scene2D: move a glowing player with WASD/arrows,
/// collect targets, and track score with a UIX HUD.
/// </summary>
public sealed class MainScene : Scene2D
{
    private static readonly Vector3 WallColor = new(0.45f, 0.48f, 0.56f);
    private static readonly Vector3 PlayerColor = new(0.35f, 0.85f, 1.0f);
    private static readonly Vector3 TargetColor = new(1.0f, 0.78f, 0.25f);

    private const float PlayerSpeed = 340.0f;
    private const float PlayerRadius = 18.0f;
    private const float TargetRadius = 14.0f;
    private const float ArenaHalfWidth = 360.0f;
    private const float ArenaHalfHeight = 220.0f;

    private readonly Random random = new();
    private readonly Label scoreLabel;

    private Vector2 playerPosition;
    private Vector2 targetPosition = new(180.0f, 90.0f);
    private Light2D? playerLight;
    private Light2D? targetLight;
    private int score;

    public MainScene()
        : base(lit: true, fancy: true)
    {
        // UI components do not touch the GPU, so they can be created in the constructor.
        var hud = UI.CreateModule();

        scoreLabel = hud.AddComponent(new Label("Score: 0  |  Move: WASD / Arrows  |  F: Toggle lighting")
        {
            Anchor = Origin.TopLeft,
            Position = new Vector2(24.0f, -24.0f),
            TextScale = 0.35f
        });

        hud.AddComponent(new Button("Reset")
        {
            Anchor = Origin.TopRight,
            Position = new Vector2(-24.0f, -24.0f),
            OnPressed = ResetGame
        });
    }

    public override void Initialize()
    {
        // Always call base.Initialize() first. GPU resources (lights, occlusion maps,
        // textures, shaders) are created here on the render thread—never in the constructor.
        base.Initialize();

        Lighting!.Ambient = new Vector3(0.14f, 0.16f, 0.22f);

        playerLight = Lighting.AddLight(new Light2D
        {
            Radius = 360.0f,
            Intensity = 1.4f,
            Size = 12.0f,
            Color = PlayerColor
        });

        targetLight = Lighting.AddLight(new Light2D
        {
            Position = targetPosition,
            Radius = 220.0f,
            Intensity = 1.2f,
            Size = 10.0f,
            Color = TargetColor
        });

        Shapes.Describe = shapes =>
        {
            // Arena border
            shapes.FillRectangle(new Vector2(-ArenaHalfWidth - 16, -ArenaHalfHeight - 16), new Vector2(ArenaHalfWidth + 16, -ArenaHalfHeight), WallColor);
            shapes.FillRectangle(new Vector2(-ArenaHalfWidth - 16, ArenaHalfHeight), new Vector2(ArenaHalfWidth + 16, ArenaHalfHeight + 16), WallColor);
            shapes.FillRectangle(new Vector2(-ArenaHalfWidth - 16, -ArenaHalfHeight), new Vector2(-ArenaHalfWidth, ArenaHalfHeight), WallColor);
            shapes.FillRectangle(new Vector2(ArenaHalfWidth, -ArenaHalfHeight), new Vector2(ArenaHalfWidth + 16, ArenaHalfHeight), WallColor);

            // Target and player
            shapes.FillCircle(targetPosition, TargetRadius, TargetColor);
            shapes.FillCircle(playerPosition, PlayerRadius, PlayerColor);
        };
    }

    public override void UpdateState(float dt)
    {
        base.UpdateState(dt);

        var keyboard = Engine.Input.Keyboard;
        var move = new Vector2(
            keyboard.Axis(Key.A, Key.D) + keyboard.Axis(Key.Left, Key.Right),
            keyboard.Axis(Key.S, Key.W) + keyboard.Axis(Key.Down, Key.Up));

        if (move.LengthSquared() > 1.0f)
            move = Vector2.Normalize(move);

        playerPosition += move * (PlayerSpeed * dt);
        playerPosition = new Vector2(
            Math.Clamp(playerPosition.X, -ArenaHalfWidth + PlayerRadius, ArenaHalfWidth - PlayerRadius),
            Math.Clamp(playerPosition.Y, -ArenaHalfHeight + PlayerRadius, ArenaHalfHeight - PlayerRadius));

        if (Vector2.Distance(playerPosition, targetPosition) <= PlayerRadius + TargetRadius)
        {
            score++;
            SpawnTarget();
            UpdateScoreLabel();
        }

        if (keyboard.WasPressed(Key.F))
        {
            Fancy = !Fancy;
            UpdateScoreLabel();
        }

        if (playerLight is not null)
            playerLight.Position = playerPosition;

        if (targetLight is not null)
            targetLight.Position = targetPosition;
    }

    private void SpawnTarget()
    {
        targetPosition = new Vector2(
            random.NextSingle() * (ArenaHalfWidth * 1.6f) - ArenaHalfWidth * 0.8f,
            random.NextSingle() * (ArenaHalfHeight * 1.6f) - ArenaHalfHeight * 0.8f);
    }

    private void ResetGame()
    {
        score = 0;
        playerPosition = Vector2.Zero;
        SpawnTarget();
        UpdateScoreLabel();
    }

    private void UpdateScoreLabel()
    {
        string mode = Fancy ? "Path-Traced" : "Direct";
        scoreLabel.Text = $"Score: {score}  |  Lighting: {mode} (F)  |  Move: WASD / Arrows";
    }
}
