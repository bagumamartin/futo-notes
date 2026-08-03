package com.futo.notes

import com.futo.notes.ui.MIN_SUPPORTED_WEBVIEW_MAJOR
import com.futo.notes.ui.isSupportedWebViewUserAgent
import com.futo.notes.ui.parseChromiumMajor
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Guards the System WebView support gate (github#8): the editor bundle can't run
 * below Chromium [MIN_SUPPORTED_WEBVIEW_MAJOR], so the shell must show the
 * "update WebView" notice there — and must NOT hide a working editor when the
 * version can't be read.
 */
class LegacyWebViewNoticeTest {
    @Test
    fun parsesChromiumMajorFromGoogleWebViewUserAgents() {
        assertEquals(83, parseChromiumMajor(GOOGLE_WEBVIEW_CHROME_83_USER_AGENT))
        assertEquals(66, parseChromiumMajor(GOOGLE_WEBVIEW_CHROME_66_USER_AGENT))
        assertEquals(120, parseChromiumMajor(GOOGLE_WEBVIEW_CHROME_120_USER_AGENT))
    }

    /**
     * Huawei WebView package versions use Huawei's numbering scheme, while the
     * default user agent reports the real Chromium engine version (github#19).
     */
    @Test
    fun supportsModernChromiumInsideHuaweiWebView() {
        assertEquals(92, parseChromiumMajor(HUAWEI_WEBVIEW_CHROME_92_USER_AGENT))
        assertTrue(isSupportedWebViewUserAgent(HUAWEI_WEBVIEW_CHROME_92_USER_AGENT))
    }

    @Test
    fun chromiumMajorsAtOrAboveFloorAreSupported() {
        assertTrue(isSupportedWebViewUserAgent(CHROME_80_USER_AGENT))
        assertTrue(isSupportedWebViewUserAgent(GOOGLE_WEBVIEW_CHROME_83_USER_AGENT))
        assertTrue(isSupportedWebViewUserAgent(GOOGLE_WEBVIEW_CHROME_120_USER_AGENT))
    }

    @Test
    fun chromiumMajorsBelowFloorAreUnsupported() {
        assertFalse(isSupportedWebViewUserAgent(GOOGLE_WEBVIEW_CHROME_66_USER_AGENT))
        assertFalse(isSupportedWebViewUserAgent(CHROME_79_USER_AGENT))
    }

    @Test
    fun missingOrUnparseableChromiumMajorIsTreatedAsSupported() {
        val userAgents = listOf(
            null,
            "Mozilla/5.0 (Linux; Android 10) AppleWebKit/537.36 Mobile Safari/537.36",
            "garbage",
            NOT_CHROME_12_USER_AGENT,
            DOTLESS_CHROME_79_USER_AGENT,
        )

        for (userAgent in userAgents) {
            assertNull(parseChromiumMajor(userAgent))
            assertTrue(isSupportedWebViewUserAgent(userAgent))
        }
    }
}

private const val GOOGLE_WEBVIEW_CHROME_66_USER_AGENT =
    "Mozilla/5.0 (Linux; Android 8.0.0; Pixel Build/OPR6.170623.013; wv) " +
        "AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/66.0.3359.158 " +
        "Mobile Safari/537.36"

private const val CHROME_79_USER_AGENT =
    "Mozilla/5.0 (Linux; Android 10; Pixel 3 Build/QQ1A.200105.002; wv) " +
        "AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/79.0.3945.116 " +
        "Mobile Safari/537.36"

private const val CHROME_80_USER_AGENT =
    "Mozilla/5.0 (Linux; Android 10; Pixel 3 Build/QQ2A.200305.002; wv) " +
        "AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/80.0.3987.132 " +
        "Mobile Safari/537.36"

private const val GOOGLE_WEBVIEW_CHROME_83_USER_AGENT =
    "Mozilla/5.0 (Linux; Android 10; Pixel 4 Build/QQ3A.200605.001; wv) " +
        "AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/83.0.4103.106 " +
        "Mobile Safari/537.36"

private const val HUAWEI_WEBVIEW_CHROME_92_USER_AGENT =
    "Mozilla/5.0 (Linux; Android 10; PPA-LX2 Build/HUAWEIPPA-LX2; wv) " +
        "AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/92.0.4515.105 " +
        "Mobile Safari/537.36"

private const val GOOGLE_WEBVIEW_CHROME_120_USER_AGENT =
    "Mozilla/5.0 (Linux; Android 13; Pixel 7 Build/TQ3A.230805.001; wv) " +
        "AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/120.0.6099.230 " +
        "Mobile Safari/537.36"

private const val NOT_CHROME_12_USER_AGENT =
    "Mozilla/5.0 (Linux; Android 10; Vendor Device Build/QKQ1.200830.002; wv) " +
        "AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 NotChrome/12.0.0.0 " +
        "Mobile Safari/537.36"

private const val DOTLESS_CHROME_79_USER_AGENT =
    "Mozilla/5.0 (Linux; Android 10; Vendor Device Build/QKQ1.200830.002; wv) " +
        "AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/79beta " +
        "Mobile Safari/537.36"
