use super::*;

fn fatal_error(frame: &str) -> String {
    format!(
        "#\n# A fatal error has been detected by the Java Runtime Environment:\n#\n#  EXCEPTION_ACCESS_VIOLATION (0xc0000005) at pc=0x00007ffb1a2b3c4d, pid=18244, tid=9876\n#\n# JRE version: OpenJDK Runtime Environment (25.0.1+8)\n# Problematic frame:\n# {frame}\n#\n\n---------------  T H R E A D  ---------------\n\nNative frames: (J=compiled Java code, j=interpreted, Vv=VM code, C=native code)\n{frame}\n"
    )
}

fn crash_report(exception: &str) -> String {
    format!(
        "---- Minecraft Crash Report ----\n// Oops.\n\nTime: 2026-12-01 21:13:05\nDescription: Rendering overlay\n\n{exception}\n\tat knot//com.mojang.renderpearl.impl.Device.submit(Device.java:88)\n\tat knot//net.minecraft.client.Minecraft.run(Minecraft.java:912)\n\n\nA detailed walkthrough of the error, its code path and all known details is as follows:\n---------------------------------------------------------------------------------------\n"
    )
}

#[test]
fn names_the_vendor_of_the_graphics_driver_a_jvm_crashed_in() {
    for (frame, driver) in [
        ("C  [igxelpicd64.dll+0x1b6d01]", GpuDriver::Intel),
        ("C  [igxehpgicd64.dll+0x9a3f12]", GpuDriver::Intel),
        ("C  [igxelpgicd64.dll+0x2c11e0]", GpuDriver::Intel),
        ("C  [ig11icd64.dll+0x4f5a2b]", GpuDriver::Intel),
        ("C  [ig9icd64.dll+0x1d3c40]", GpuDriver::Intel),
        ("C  [igc64.dll+0x7a1c3]", GpuDriver::Intel),
        ("C  [nvoglv64.dll+0xb9f284]", GpuDriver::Nvidia),
        ("C  [nvgpucomp64.dll+0x1c2d3e]", GpuDriver::Nvidia),
        ("C  [amdvlk64.dll+0x3e4f50]", GpuDriver::Amd),
        ("C  [atio6axx.dll+0x1512fe5]", GpuDriver::Amd),
    ] {
        assert_eq!(
            GpuDriver::find(ReportKind::Jvm, &fatal_error(frame), true),
            Some(driver),
            "{frame}"
        );
    }
}

#[test]
fn leaves_out_crashes_outside_a_windows_graphics_driver() {
    for frame in [
        "C  [freetype.dll+0x1dd4]",
        "V  [jvm.dll+0x2b1c3d]",
        "C  [nvspcap64.dll+0x2a1b]",
        "C  [igxelpicd64.dll.bak+0x1b6d01]",
        "C  [AppleIntelKBLGraphicsGLDriver+0x1c6c5]",
        "C  [GLEngine+0x1a2b3]",
        "C  [libGL.dylib+0x3f12]",
        "J 4567 c2 net.minecraft.Foo.bar(I)V (120 bytes) @ 0x000001f2a3b4c5d6 [0x000001f2a3b4c400+0x00000000000001d6]",
    ] {
        assert_eq!(
            GpuDriver::find(ReportKind::Jvm, &fatal_error(frame), true),
            None,
            "{frame}"
        );
    }
}

#[test]
fn reads_only_the_problematic_frame_and_not_frames_further_down_the_stack() {
    let deeper = fatal_error("C  [freetype.dll+0x1dd4]").replace(
        "C  [freetype.dll+0x1dd4]\n",
        "C  [freetype.dll+0x1dd4]\nC  [nvoglv64.dll+0xb9f284]\n",
    );
    assert_eq!(GpuDriver::find(ReportKind::Jvm, &deeper, true), None);
}

#[test]
fn guides_without_a_vendor_when_the_renderer_lost_the_gpu() {
    for exception in [
        "com.mojang.renderpearl.api.device.GpuDeviceLossException: Device lost (VK_ERROR_DEVICE_LOST)",
        "com.mojang.renderpearl.api.device.GpuDeviceLossException",
        "java.lang.IllegalStateException: Failed to complete GPU fence",
        "java.lang.RuntimeException: Frame failed\n\tat knot//net.minecraft.client.Foo.bar(Foo.java:1)\nCaused by: java.lang.IllegalStateException: Failed to complete GPU fence: timed out",
    ] {
        assert_eq!(
            GpuDriver::find(ReportKind::Minecraft, &crash_report(exception), true),
            Some(GpuDriver::Unknown),
            "{exception}"
        );
    }
}

#[test]
fn leaves_out_running_out_of_video_memory_and_other_renderer_errors() {
    for exception in [
        "com.mojang.renderpearl.api.device.GpuOutOfMemoryException: Out of device memory",
        "java.lang.IllegalStateException: Atlas is too big",
        "com.mojang.renderpearl.api.device.GpuDeviceLossExceptionHandler: not a device loss",
    ] {
        assert_eq!(
            GpuDriver::find(ReportKind::Minecraft, &crash_report(exception), true),
            None,
            "{exception}"
        );
    }
    let walkthrough = crash_report("java.lang.NullPointerException").replace(
        "-------\n",
        "-------\n\nCaused by: com.mojang.renderpearl.api.device.GpuDeviceLossException\n",
    );
    assert_eq!(
        GpuDriver::find(ReportKind::Minecraft, &walkthrough, true),
        None
    );
}

#[test]
fn does_not_guide_a_mac_whose_graphics_driver_comes_with_the_os() {
    let lost = crash_report("com.mojang.renderpearl.api.device.GpuDeviceLossException");
    assert_eq!(GpuDriver::find(ReportKind::Minecraft, &lost, false), None);
}
