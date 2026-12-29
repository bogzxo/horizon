# 3D: hair and secondary motion

## `Hair3D`

Hair as strands on the head of a figure, on the entity with its `Mesh3D` and `Animator3D`. Replaces the hair cards of the model up to about 30 m from the camera. With the quality `performance` and in browsers, the hair cards are drawn.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `groom` | asset | `""` | The `.groom` file made for the model, for example `models/figure.groom`. It names the bones that the strands follow. |
| `color` | color | `0x3c2e25` | Color at the roots. |
| `tip_color` | color | `0x544032` | Color at the tips. |
| `thickness` | float | `0.12` | Thickness of a strand in millimeters. |
| `density` | float | `1` | Fraction of the strands in the file that are drawn, from 0 to 1. |
| `gloss` | float | `0.5` | Gloss, from 0 (dull) to 1 (narrow, bright highlights). |

## `SoftMotion3D`

Adjusts the secondary motion of a character: follow-through of trunk, head and arms, landing, breathing, soft tissue, hair and skirts. Every `Mesh3D` with an `Animator3D` and a known skeleton has it by default, so add this only to change it. Feet and aim stay exact.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `amount` | float | `1` | Strength of all of it, from 0 to 2. With 0 only the clips move the model. |
| `follow` | float | `1` | How far head, trunk and arms lag behind, how far the trunk leans when starting, stopping and turning, and how far the knees bend on landing. From 0 to 2. |
| `breathing` | float | `1` | Depth of breathing, from 0 to 2. |
| `breaths` | float | `15` | Breaths per minute at rest. Up to 2.4 times as many after running. |
| `weight_shift` | float | `1` | How far a standing character shifts its weight between its legs, from 0 to 2. |
| `tension` | float | `0.5` | How much muscles tighten while running and jumping, from 0 to 1. |
| `build` | auto, slim, muscular, heavy, older | `auto` | Body type. Sets how far soft tissue moves and how fast it oscillates. `auto` uses the waist of the model to tell `slim` from `heavy`. |
| `chest` | [a group](#softmotion3dchest) | | Soft tissue of the chest. |
| `belly` | [a group](#softmotion3dbelly) | | Soft tissue of the belly. |
| `buttocks` | [a group](#softmotion3dbelly) | | Soft tissue of the buttocks. |
| `thighs` | [a group](#softmotion3dbelly) | | Soft tissue of the thighs. |
| `calves` | [a group](#softmotion3dbelly) | | Soft tissue of the calves. |
| `arms` | [a group](#softmotion3dbelly) | | Soft tissue of the upper arms. |
| `cheeks` | [a group](#softmotion3dbelly) | | Soft tissue of the cheeks. |
| `neck` | [a group](#softmotion3dbelly) | | Skin below the neck of an animal. |

### `SoftMotion3D.chest`

Soft tissue of the chest.

| | Type | Without it | |
| --- | --- | --- | --- |
| `amount` | float | `1` | Strength of this part, from 0 (firm) to 3. Multiplied by the `amount` of the component. |
| `stiffness` | float? | `null` | Oscillation frequency in hertz, 1 to 20. Higher values are stiffer. If not set, `build` decides. |
| `damping` | float? | `null` | Damping ratio, 0.05 to 1. With 1 it doesn't overshoot. If not set, the measured value is used. |
| `limit` | float? | `null` | Maximum displacement in meters. If not set, `build` and the size of the model decide. |
| `mass` | float? | `null` | Mass in kilograms. More mass oscillates slower and further. If not set, it is computed from the mesh. |
| `gravity` | float | `1` | How far it sags to another side when the body bends or lies down, from 0 to 2. |
| `cover` | float | `0.5` | Support by clothes, from 0 (none) to 1 (doesn't move). 0.5 is an everyday bra, 0.63 a sports bra. |
| `left` | float | `1` | Strength on the left side, from 0 to 2. |
| `right` | float | `1` | Strength on the right side, from 0 to 2. |

### `SoftMotion3D.belly`

Soft tissue of the belly. The same fields apply to `buttocks`, `thighs`, `calves`, `arms`, `cheeks`, `neck`.

| | Type | Without it | |
| --- | --- | --- | --- |
| `amount` | float | `1` | Strength of this part, from 0 (firm) to 3. Multiplied by the `amount` of the component. |
| `stiffness` | float? | `null` | Oscillation frequency in hertz, 1 to 20. Higher values are stiffer. If not set, `build` decides. |
| `damping` | float? | `null` | Damping ratio, 0.05 to 1. With 1 it doesn't overshoot. If not set, the measured value is used. |
| `limit` | float? | `null` | Maximum displacement in meters. If not set, `build` and the size of the model decide. |
| `mass` | float? | `null` | Mass in kilograms. More mass oscillates slower and further. If not set, it is computed from the mesh. |
| `gravity` | float | `1` | How far it sags to another side when the body bends or lies down, from 0 to 2. |
| `cover` | float | `0` | How firmly clothes or armor hold it, from 0 to 1. With 1 it doesn't move. |
| `left` | float | `1` | Strength on the left side, from 0 to 2. |
| `right` | float | `1` | Strength on the right side, from 0 to 2. |
