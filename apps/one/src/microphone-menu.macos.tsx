import { AVCaptureDevice } from 'one/macos/AVFoundation'
import { NotificationCenter } from 'one/macos/Foundation'
import { useEffect, useState } from 'react'
import { AppearanceMenu } from './appearance-menu'
import { desktopText, type DesktopLocale } from './desktop-language'

export function MicrophoneMenu({
  locale,
  value,
  change,
}: {
  locale: DesktopLocale
  value: string
  change(value: string): void
}) {
  const [devices, setDevices] = useState<{ value: string; label: string }[]>([])
  useEffect(() => {
    const center = NotificationCenter.default
    function refresh() {
      setDevices(
        AVCaptureDevice.devicesFor('audio')
          .filter((device) => device.isConnected)
          .map((device) => ({
            value: device.uniqueID,
            label: device.localizedName,
          })),
      )
    }
    const observers = [
      AVCaptureDevice.wasConnectedNotification,
      AVCaptureDevice.wasDisconnectedNotification,
    ].map((event) => center.addObserver(event, null, null, refresh))
    refresh()
    return () => {
      for (const observer of observers) center.removeObserver(observer)
    }
  }, [])
  return (
    <AppearanceMenu
      value={value}
      change={change}
      row={{
        field: 'voiceInputDeviceUid',
        label: desktopText(locale, 'settings.microphone'),
        options: [
          {
            value: '',
            label: desktopText(locale, 'settings.microphone_system_default'),
          },
          ...devices,
        ],
        formatValue: () => desktopText(locale, 'settings.microphone_device_missing'),
      }}
    />
  )
}
