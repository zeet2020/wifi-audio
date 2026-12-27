plugins { id("com.android.application") version "9.5.3" }

val ndk = "29.0.14206865"
val abis = mapOf("arm64-v8a" to "aarch64-linux-android", "x86_64" to "x86_64-linux-android") // phones, emulator

android {
    namespace = "com.wifiaudio.receiver"
    compileSdk = 36
    buildToolsVersion = "36.1.0"
    ndkVersion = ndk
    defaultConfig {
        minSdk = 26 // AAudio
        targetSdk = 36
        versionCode = 9
        versionName = "0.6.1"
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    sourceSets["main"].jniLibs.directories.add("build/rustLibs")
    sourceSets["main"].assets.directories.add("build/licenses")
}

val cargoBuild by tasks.registering(Exec::class) {
    val sdk = providers.environmentVariable("ANDROID_HOME").get()
    val out = layout.buildDirectory.dir("rustLibs").get().asFile
    val target = file("rust/target")
    val libs = abis
    val notices = listOf("LICENSE", "THIRD-PARTY.txt").map { file("../$it") }
    val assets = layout.buildDirectory.dir("licenses").get().asFile
    workingDir = file("rust")
    commandLine(listOf("cargo", "build", "--release") + abis.values.flatMap { listOf("--target", it) })
    abis.values.forEach {
        environment(
            "CARGO_TARGET_${it.uppercase().replace('-', '_')}_LINKER",
            "$sdk/ndk/$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin/${it}26-clang",
        )
    }
    doLast {
        notices.forEach { it.copyTo(assets.resolve(it.name), true) }
        libs.forEach { (abi, triple) ->
            target.resolve("$triple/release/libreceiver.so").copyTo(out.resolve("$abi/libreceiver.so"), true)
        }
    }
}
tasks.named("preBuild") { dependsOn(cargoBuild) }
