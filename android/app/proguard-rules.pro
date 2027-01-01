# Keep attributes for reflection, annotations, and readable stack traces.
-keepattributes Signature,InnerClasses,EnclosingMethod,RuntimeVisibleAnnotations,SourceFile,LineNumberTable

# Keep JNI bridge object, INSTANCE field, and all native methods.
-keep class com.p2premote.app.P2pNative {
    public static com.p2premote.app.P2pNative INSTANCE;
    native <methods>;
    *;
}

# Keep Media3 PlayerView, FFmpeg software decoder (instantiated via reflection), and custom View XML constructors.
-keep class androidx.media3.ui.PlayerView { *; }
-keep class androidx.media3.decoder.ffmpeg.** { *; }
-keepclassmembers class * extends android.view.View {
    public <init>(android.content.Context);
    public <init>(android.content.Context, android.util.AttributeSet);
    public <init>(android.content.Context, android.util.AttributeSet, int);
}

# Keep org.json and ZXing classes safe.
-keep class org.json.** { *; }
-keep class com.google.zxing.** { *; }

# Suppress harmless warnings for optional compile-time annotation references.
-dontwarn org.jetbrains.annotations.**
-dontwarn javax.annotation.**
