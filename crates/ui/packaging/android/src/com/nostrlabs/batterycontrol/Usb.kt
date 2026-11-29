package com.nostrlabs.batterycontrol

import android.annotation.SuppressLint
import android.content.Context
import android.hardware.usb.UsbConstants
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbDeviceConnection
import android.hardware.usb.UsbEndpoint
import android.hardware.usb.UsbInterface
import android.hardware.usb.UsbManager
import java.io.IOException

class Usb private constructor(
    private val manager: UsbManager,
    private val device: UsbDevice,
) {
    private val connection: UsbDeviceConnection
    private val claimed = ArrayList<UsbInterface>()
    private val bulkIn: UsbEndpoint
    private val bulkOut: UsbEndpoint
    private val controlIface: Int

    init {
        connection = manager.openDevice(device) ?: throw IOException("Android would not open ${device.deviceName}")
        val all = (0 until device.interfaceCount).map { device.getInterface(it) }
        val data = all.firstOrNull { endpoints(it) != null } ?: run {
            connection.close()
            throw IOException("${device.deviceName} has no pair of bulk endpoints")
        }
        val comm = all.firstOrNull { it.interfaceClass == UsbConstants.USB_CLASS_COMM }
        for (i in listOfNotNull(comm, data)) {
            if (!connection.claimInterface(i, true)) {
                close()
                throw IOException("another app is using ${device.deviceName}")
            }
            claimed.add(i)
        }
        val (i, o) = endpoints(data)!!
        bulkIn = i
        bulkOut = o
        controlIface = comm?.id ?: data.id
    }

    private fun endpoints(i: UsbInterface): Pair<UsbEndpoint, UsbEndpoint>? {
        var input: UsbEndpoint? = null
        var output: UsbEndpoint? = null
        for (e in 0 until i.endpointCount) {
            val ep = i.getEndpoint(e)
            if (ep.type != UsbConstants.USB_ENDPOINT_XFER_BULK) continue
            if (ep.direction == UsbConstants.USB_DIR_IN) input = input ?: ep else output = output ?: ep
        }
        return if (input != null && output != null) input to output else null
    }

    fun iface(): Int = controlIface

    fun maxPacket(): Int = bulkIn.maxPacketSize

    fun control(requestType: Int, request: Int, value: Int, index: Int, data: ByteArray, length: Int, timeoutMs: Int): ByteArray {
        val incoming = requestType and UsbConstants.USB_DIR_IN != 0
        val buf = if (incoming) ByteArray(length) else data
        val n = connection.controlTransfer(requestType, request, value, index, buf, buf.size, timeoutMs)
        if (n < 0) throw IOException("the adapter refused USB request ${"%02x".format(request)}")
        return if (incoming) buf.copyOf(n) else ByteArray(0)
    }

    fun bulkOut(data: ByteArray, timeoutMs: Int) {
        var sent = 0
        while (sent < data.size) {
            val chunk = data.copyOfRange(sent, data.size)
            val n = connection.bulkTransfer(bulkOut, chunk, chunk.size, timeoutMs)
            if (n <= 0) {
                if (gone()) throw IOException("the USB adapter was unplugged")
                throw IOException("the USB adapter did not take the bytes within $timeoutMs ms")
            }
            sent += n
        }
    }

    fun bulkIn(max: Int, timeoutMs: Int): ByteArray? {
        val buf = ByteArray(max)
        val n = connection.bulkTransfer(bulkIn, buf, max, timeoutMs)
        if (n > 0) return buf.copyOf(n)
        return if (gone()) null else ByteArray(0)
    }

    private fun gone(): Boolean = manager.deviceList.values.none { it.deviceName == device.deviceName }

    fun close() {
        for (i in claimed) connection.releaseInterface(i)
        claimed.clear()
        connection.close()
    }

    companion object {
        @SuppressLint("NewApi")
        fun list(context: Context): String {
            val manager = context.getSystemService(Context.USB_SERVICE) as? UsbManager ?: return ""
            val out = StringBuilder()
            for (d in manager.deviceList.values) {
                val cdc = (0 until d.interfaceCount).any { d.getInterface(it).interfaceClass == UsbConstants.USB_CLASS_CDC_DATA }
                val allowed = if (manager.hasPermission(d)) "1" else "0"
                val product = try { d.productName ?: "" } catch (e: SecurityException) { "" }
                out.append(d.deviceName).append('\t')
                    .append("%04x".format(d.vendorId)).append('\t')
                    .append("%04x".format(d.productId)).append('\t')
                    .append(if (cdc) "1" else "0").append('\t')
                    .append(allowed).append('\t')
                    .append(product.replace('\t', ' ').replace('\n', ' ')).append('\n')
            }
            return out.toString()
        }

        fun open(context: Context, name: String): Usb {
            val manager = context.getSystemService(Context.USB_SERVICE) as UsbManager
            val device = manager.deviceList.values.firstOrNull { it.deviceName == name }
                ?: throw IOException("the USB adapter is not plugged in any more")
            if (!manager.hasPermission(device)) throw IOException("Battery control may not use this USB adapter yet")
            return Usb(manager, device)
        }
    }
}
