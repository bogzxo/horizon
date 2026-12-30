# 3D: hair, clothes and secondary motion

## `Hair3D`

Hair as strands on the head of a figure, on the entity with its `Mesh3D` and `Animator3D`. Replaces the hair cards of the model up to about 30 m from the camera. With the quality `performance` and in browsers, the hair cards are drawn.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `groom` | asset | `""` | The `.groom` file made for the model, for example `models/figure.groom`. It names the bones that the strands follow. |
| `color` | color | `0x3c2e25` | Color of the hair in neutral light, near the roots. |
| `tip_color` | color | `0x544032` | Color of the hair in neutral light, toward the tips. |
| `root_darkness` | float | `0.35` | How much darker the hair is where it leaves the scalp, from 0 to 1. The painted scalp of the model takes the same color. |
| `variation` | float | `0.3` | Difference in color from strand to strand, from 0 to 1. |
| `gloss` | float | `0.5` | Gloss, from 0 (dull) to 1 (narrow, bright highlights). |
| `density` | float | `1` | Amount of hair, from 0 to 2. Up to 1, it is the fraction of the strands in the file. Above 1, the strands are wider. |
| `length` | float | `1` | Length relative to the file, from 0.1 to 1.5. Hair tied into a ponytail keeps its length. |
| `thickness` | float | `0.12` | Thickness of a strand at the root in millimeters. |
| `tip_thickness` | float | `0.05` | Thickness of a strand at the tip in millimeters. |
| `clumping` | float | `0` | How much strands join into locks toward the tips, from 0 (as in the file) to 1. |
| `wave` | float | `0` | Strength of waves or curls, from 0 (as in the file) to 1. |
| `wave_length` | float | `0.08` | Distance between two waves in meters, from 0.02 to 1. Short waves are curls. |
| `frizz` | float | `0` | How far single strands stand off, from 0 to 1. |
| `fringe` | [a group](#hair3dfringe) | | Hair beside or over the face and the short hairs above the forehead. |
| `crown` | [a group](#hair3dfringe) | | Hair on top of the head. |
| `sides` | [a group](#hair3dfringe) | | Hair above and behind the ears. |
| `nape` | [a group](#hair3dfringe) | | Hair at the back of the neck. |
| `tail` | [a group](#hair3dfringe) | | The ponytail or braid: hair that hangs from bones of its own. |

### `Hair3D.fringe`

Hair beside or over the face and the short hairs above the forehead. The same fields apply to `crown`, `sides`, `nape`, `tail`.

| | Type | Without it | |
| --- | --- | --- | --- |
| `density` | float | `1` | Amount of hair in this region, from 0 to 2. Multiplied by the `density` of the component. |
| `length` | float | `1` | Length in this region, from 0.1 to 1.5. Multiplied by the `length` of the component. Hair tied into a ponytail can't be longer than in the file. |

## `Garment3D`

A garment on a figure, on the entity with its `Mesh3D` and `Animator3D`. A figure has one for each garment. If two use the same slot and layer, the last one is worn.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `garment` | asset | `""` | The garment, for example `clothes/jacket.garment.hor`. The file names the model, the slot and the material. It can set a layer from 0 to 9. |
| `tint` | color | `0xffffff` | Color multiplied with that of the fabric. |
| `denier` | float | `0` | Density of a sheer fabric, from 5 to 100. 0 uses the value of the material. |
| `wear` | float | `1` | How worn the garment is, from 0 (new) to 1. Multiplied with `wear.amount` of the material. |

## `Outfit3D`

Lets scripts change the clothes of a figure, on the entity with its `Mesh3D` and `Animator3D`.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `hide_covered` | bool | `true` | Whether the parts of the body that the clothes cover are not drawn, so they can't come through the clothes. |
| `wear(garment: asset, tint?: color, denier?: float)` |  | | Puts on a garment, for example `me.outfit.wear(garments.jacket, tint: 0x443322)`. Replaces what is worn in the same slot and layer. A garment in the slot `full` also replaces `top` and `legs`. |
| `take_off(slot: choice)` |  | | Takes off all garments in a slot, on every layer. |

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
