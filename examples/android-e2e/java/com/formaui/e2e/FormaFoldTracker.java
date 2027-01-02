package com.formaui.e2e;

import android.app.Activity;
import android.graphics.Rect;
import android.os.Handler;
import android.os.Looper;
import android.util.DisplayMetrics;
import android.util.Log;
import java.lang.ref.WeakReference;
import java.lang.reflect.InvocationHandler;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.util.List;
import java.util.concurrent.Executor;

/**
 * Reflection-based {@code androidx.window.layout.FoldingFeature} listener that keeps
 * compilation compatible with bare {@code android-35/android.jar} (zero Gradle / AndroidX JAR
 * required at build time). Never fakes a fold posture when {@code androidx.window} is absent.
 */
final class FormaFoldTracker {
    private static final String TAG = "FORMA_FOLD";

    private Object adapter;
    private Method removeMethod;
    private Object consumer;
    private boolean missingLogged;

    void start(final Activity activity, final float density) {
        if (activity == null || adapter != null) {
            return;
        }
        final float safeDensity = Float.isFinite(density) && density > 0.0f ? density : 1.0f;
        try {
            Class<?> trackerClass = Class.forName("androidx.window.layout.WindowInfoTracker");
            Class<?> adapterClass =
                    Class.forName("androidx.window.java.layout.WindowInfoTrackerCallbackAdapter");
            Class<?> consumerClass = Class.forName("androidx.core.util.Consumer");
            Class<?> infoClass = Class.forName("androidx.window.layout.WindowLayoutInfo");
            final Class<?> foldingClass = Class.forName("androidx.window.layout.FoldingFeature");

            Method getOrCreate = trackerClass.getMethod("getOrCreate", Activity.class);
            Object tracker = getOrCreate.invoke(null, activity);
            Object callbackAdapter = adapterClass.getConstructor(trackerClass).newInstance(tracker);
            final Method getDisplayFeatures = infoClass.getMethod("getDisplayFeatures");
            final Method getState = foldingClass.getMethod("getState");
            final Method getBounds = foldingClass.getMethod("getBounds");
            Method addMethod = adapterClass.getMethod(
                    "addWindowLayoutInfoListener", Activity.class, Executor.class, consumerClass);
            Method rmMethod = adapterClass.getMethod(
                    "removeWindowLayoutInfoListener", consumerClass);

            ClassLoader loader = trackerClass.getClassLoader();
            if (loader == null) {
                loader = activity.getClassLoader();
            }
            final WeakReference<Activity> activityRef = new WeakReference<>(activity);
            Object proxy = Proxy.newProxyInstance(
                    loader,
                    new Class<?>[] {consumerClass},
                    new InvocationHandler() {
                        @Override
                        public Object invoke(Object proxyObj, Method method, Object[] args) {
                            String name = method.getName();
                            if ("equals".equals(name)) {
                                return args != null && args.length == 1 && proxyObj == args[0];
                            }
                            if ("hashCode".equals(name)) {
                                return System.identityHashCode(proxyObj);
                            }
                            if ("toString".equals(name)) {
                                return "FormaFoldTracker$ConsumerProxy@"
                                        + Integer.toHexString(System.identityHashCode(proxyObj));
                            }
                            if ("accept".equals(name) && args != null && args.length == 1 && args[0] != null) {
                                float currentDensity = readCurrentDensity(activityRef.get(), safeDensity);
                                handleLayoutInfo(
                                        args[0],
                                        getDisplayFeatures,
                                        foldingClass,
                                        getState,
                                        getBounds,
                                        currentDensity);
                            }
                            return null;
                        }
                    });

            final Handler handler = new Handler(Looper.getMainLooper());
            Executor mainExecutor = new Executor() {
                @Override
                public void execute(Runnable command) {
                    handler.post(command);
                }
            };
            addMethod.invoke(callbackAdapter, activity, mainExecutor, proxy);
            this.adapter = callbackAdapter;
            this.removeMethod = rmMethod;
            this.consumer = proxy;
        } catch (ClassNotFoundException
                | NoSuchMethodException
                | InstantiationException
                | IllegalAccessException
                | InvocationTargetException
                | LinkageError
                | SecurityException e) {
            if (!missingLogged) {
                missingLogged = true;
                Log.w(TAG, "androidx.window FoldingFeature unavailable: " + e.getClass().getSimpleName());
            }
            stop();
        }
    }

    private static void handleLayoutInfo(
            Object layoutInfo,
            Method getDisplayFeatures,
            Class<?> foldingClass,
            Method getState,
            Method getBounds,
            float density) {
        try {
            Object rawFeatures = getDisplayFeatures.invoke(layoutInfo);
            if (!(rawFeatures instanceof List<?>)) {
                FormaSurfaceView.dispatchFoldPosture(false, 0, 0.0f, 0.0f, 0.0f, 0.0f);
                return;
            }
            for (Object feature : (List<?>) rawFeatures) {
                if (feature != null && foldingClass.isInstance(feature)) {
                    Object stateObj = getState.invoke(feature);
                    String stateName = stateObj == null ? "" : stateObj.toString();
                    int stateCode = "FLAT".equals(stateName)
                            ? 1
                            : ("HALF_OPENED".equals(stateName) ? 2 : 0);
                    Object boundsObj = getBounds.invoke(feature);
                    float xDp = 0.0f;
                    float yDp = 0.0f;
                    float wDp = 0.0f;
                    float hDp = 0.0f;
                    if (boundsObj instanceof Rect) {
                        Rect r = (Rect) boundsObj;
                        xDp = toNonNegativeDp(r.left, density);
                        yDp = toNonNegativeDp(r.top, density);
                        wDp = toNonNegativeDp(r.width(), density);
                        hDp = toNonNegativeDp(r.height(), density);
                    }
                    FormaSurfaceView.dispatchFoldPosture(true, stateCode, xDp, yDp, wDp, hDp);
                    return;
                }
            }
            FormaSurfaceView.dispatchFoldPosture(false, 0, 0.0f, 0.0f, 0.0f, 0.0f);
        } catch (IllegalAccessException | InvocationTargetException | LinkageError | SecurityException ignored) {
            Log.w(TAG, "failed reading FoldingFeature posture");
        }
    }

    private static float readCurrentDensity(Activity activity, float fallback) {
        if (activity != null && activity.getResources() != null) {
            DisplayMetrics dm = activity.getResources().getDisplayMetrics();
            if (dm != null && Float.isFinite(dm.density) && dm.density > 0.0f) {
                return dm.density;
            }
        }
        return Float.isFinite(fallback) && fallback > 0.0f ? fallback : 1.0f;
    }

    private static float toNonNegativeDp(int px, float density) {
        float dp = px / density;
        return Float.isFinite(dp) ? Math.max(0.0f, dp) : 0.0f;
    }

    void stop() {
        try {
            if (adapter != null && removeMethod != null && consumer != null) {
                removeMethod.invoke(adapter, consumer);
            }
        } catch (IllegalAccessException
                | InvocationTargetException
                | LinkageError
                | SecurityException e) {
            Log.w(TAG, "removeWindowLayoutInfoListener failed: " + e.getClass().getSimpleName());
        } finally {
            adapter = null;
            removeMethod = null;
            consumer = null;
        }
    }
}
