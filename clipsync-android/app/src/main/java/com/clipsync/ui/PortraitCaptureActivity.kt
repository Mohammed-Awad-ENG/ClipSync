package com.clipsync.ui

import com.journeyapps.barcodescanner.CaptureActivity

/**
 * Portrait-locked scanner activity so ZXing does not force landscape orientation.
 */
class PortraitCaptureActivity : CaptureActivity()
