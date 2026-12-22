# Host scheduling and draw lifetime

The primary and secondary hosts sample horizon_ui::motion::has_active_motion during policy synchronization. The query reads the shared movement lease. A worker starting motion while a host sleeps must still wake the event loop. Hidden windows stay idle. Low power shortens the input window to 250 ms. Battery alone retains 500 ms. The existing 150 ms demand hold remains. Rate changes use the previous admitted boundary, and future deadlines can wake the scheduler to reassess demand without bypassing a hard cap. These choices follow the demand and frame boundary rules in FramePacer.cs and WindowManager.Pacing.cs.

The following checks passed 28 root and three graphics cases on 20 December 2026. The root cases include [held draws](held-frame.md), deadline and power changes, output selection and padded capture. The graphics cases check nested and unwinding scopes and texture lifetime. Logs are hdr-native.log and hdr-graphics.log in the C target's host-lifecycle directory. These deterministic checks do not measure wake latency, real display changes or battery use.

```powershell
cargo test --locked -p horizon --lib -- held_draw_tests pacing_tests hdr_plan_tests color_tests float_capture
cargo test --locked -p horizon-graphics --lib -- ui_hdr held_canvas
```
