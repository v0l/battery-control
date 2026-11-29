package com.nostrlabs.batterycontrol

import android.Manifest
import android.annotation.SuppressLint
import android.app.NativeActivity
import android.app.PendingIntent
import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.hardware.usb.UsbManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.util.Log
import android.view.WindowInsets

@SuppressLint("MissingPermission")
class MainActivity : NativeActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        System.loadLibrary("battery_control_ui")
        super.onCreate(savedInstanceState)
        if (!asked() && adapter() != null && missing().isNotEmpty()) askBluetooth()
    }

    override fun onDestroy() {
        super.onDestroy()
        if (isFinishing) android.os.Process.killProcess(android.os.Process.myPid())
    }

    fun extra(): String = intent?.getStringExtra("mode") ?: ""

    fun storageDir(): String = filesDir.absolutePath

    private fun prefs() = getSharedPreferences("platform", Context.MODE_PRIVATE)

    private fun asked() = prefs().getBoolean("asked_bluetooth", false)

    private fun adapter(): BluetoothAdapter? =
        (getSystemService(Context.BLUETOOTH_SERVICE) as? BluetoothManager)?.adapter

    private fun granted(p: String) = checkSelfPermission(p) == PackageManager.PERMISSION_GRANTED

    private fun wanted(): Array<String> =
        if (Build.VERSION.SDK_INT >= 31) arrayOf(Manifest.permission.BLUETOOTH_SCAN, Manifest.permission.BLUETOOTH_CONNECT)
        else arrayOf(Manifest.permission.ACCESS_FINE_LOCATION)

    private fun missing() = wanted().filter { !granted(it) }

    fun bluetoothState(): String {
        val a = adapter() ?: return "none"
        val missing = missing()
        if (missing.isNotEmpty()) {
            return if (prefs().getBoolean("blocked", false)) "blocked" else "denied"
        }
        prefs().edit().putBoolean("blocked", false).apply()
        return try {
            if (a.isEnabled) "ready" else "off"
        } catch (e: SecurityException) {
            "denied"
        }
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode != ASK_BLUETOOTH || permissions.isEmpty()) return
        val refused = permissions.filterIndexed { i, _ -> grantResults.getOrNull(i) != PackageManager.PERMISSION_GRANTED }
        val blocked = refused.isNotEmpty() && refused.none { shouldShowRequestPermissionRationale(it) }
        prefs().edit().putBoolean("blocked", blocked).apply()
    }

    fun askBluetooth() {
        runOnUiThread {
            val missing = missing()
            if (missing.isNotEmpty()) {
                prefs().edit().putBoolean("asked_bluetooth", true).apply()
                requestPermissions(missing.toTypedArray(), ASK_BLUETOOTH)
            } else if (adapter()?.isEnabled == false) {
                try {
                    startActivity(Intent(BluetoothAdapter.ACTION_REQUEST_ENABLE))
                } catch (e: Exception) {
                    Log.w(TAG, "cannot ask to turn Bluetooth on", e)
                }
            }
        }
    }

    fun openSettings() {
        runOnUiThread {
            try {
                startActivity(
                    Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null))
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                )
            } catch (e: Exception) {
                Log.w(TAG, "cannot open the app settings", e)
            }
        }
    }

    fun usbHost(): Boolean = packageManager.hasSystemFeature(PackageManager.FEATURE_USB_HOST)

    fun usbDevices(): String = Usb.list(this)

    fun askUsb(name: String) {
        val manager = getSystemService(Context.USB_SERVICE) as? UsbManager ?: return
        val device = manager.deviceList.values.firstOrNull { it.deviceName == name } ?: return
        val flags = if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0
        val intent = PendingIntent.getBroadcast(this, 0, Intent(USB_PERMISSION).setPackage(packageName), flags)
        runOnUiThread { manager.requestPermission(device, intent) }
    }

    fun openUsb(name: String): Usb = Usb.open(this, name)

    fun insets(): String {
        val root = window?.decorView?.rootWindowInsets ?: return "0 0 0 0"
        val d = resources.displayMetrics.density
        if (Build.VERSION.SDK_INT >= 30) {
            val i = root.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.ime())
            return "${i.top / d} ${i.right / d} ${i.bottom / d} ${i.left / d}"
        }
        @Suppress("DEPRECATION")
        return "${root.systemWindowInsetTop / d} ${root.systemWindowInsetRight / d} ${root.systemWindowInsetBottom / d} ${root.systemWindowInsetLeft / d}"
    }

    fun leave() {
        runOnUiThread { moveTaskToBack(true) }
    }

    companion object {
        const val TAG = "batterycontrol"
        const val ASK_BLUETOOTH = 4713
        const val USB_PERMISSION = "com.nostrlabs.batterycontrol.USB_PERMISSION"
    }
}
