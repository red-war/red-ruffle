package {
	import flash.display.MovieClip;
	import flash.utils.ByteArray;

	// Decodes and decrypts data in ActionScript, in ways that can or can't be done natively without anybody noticing.
	public class Test extends MovieClip {
		public function Test() {
			trace("// Base64");
			for each (var text: String in ["", "Zg==", "Zm8=", "Zm9v", "Zm9vYmFy", "+/+/", "Zm9vYg==Zm9v", "Zm9", "Zm 9", "Zm9\u4E00"]) {
				describe(Base64.decodeToByteArray(text));
			}
			try {
				describe(Base64.decodeToByteArray(null));
			} catch (error: Error) {
				trace("Error " + error.errorID);
			}

			trace("// It's the same for longer text");
			var content: ByteArray = new ByteArray();
			for (var i: int = 0; i < 1000; i++) {
				content.writeInt(i * i * 7919);
			}
			var encoded: String = Base64.encodeByteArray(content);
			trace(encoded.length, isSame(Base64.decodeToByteArray(encoded), content));

			trace("// The results are different objects");
			var first: ByteArray = Base64.decodeToByteArray("Zm9v");
			var second: ByteArray = Base64.decodeToByteArray("Zm9v");
			first.writeByte(33);
			describe(first);
			describe(second);

			trace("// Another alphabet");
			for each (text in ["Zg==", "Zm9v", "-_-_"]) {
				describe(UrlBase64.decodeToByteArray(text));
			}

			trace("// It keeps count");
			for (i = 0; i < 3; i++) {
				describe(CountingBase64.decodeToByteArray("Zm9v"));
			}
			trace("count: " + CountingBase64.count);

			trace("// It isn't Base64 at all");
			describe(Utf8.encode("Zm9v"));
			describe(Utf8.encode("\u4E00"));

			trace("// XXTEA");
			var key: ByteArray = Utf8.encode("some key 1");
			for each (text in ["a", "abcd", "abcdefg", "Some text that is a bit longer than the others, so it takes less rounds"]) {
				var data: ByteArray = XXTEA.encrypt(Utf8.encode(text), key);
				trace(data.length, hex(data).substr(0, 24));
				data.position = 1;
				key.position = 2;
				var result: ByteArray = XXTEA.decrypt(data, key);
				describe(result);
				trace("data: " + data.length, data.position, data.endian);
				trace("key: " + key.length, key.position, key.endian);
			}

			trace("// It's the same for more data");
			data = XXTEA.encrypt(content, key);
			trace(data.length, isSame(XXTEA.decrypt(data, key), content));

			trace("// Other lengths of keys");
			for each (text in ["", "a", "abcdefghijklmnop", "abcdefghijklmnopqrst"]) {
				data = XXTEA.encrypt(Utf8.encode("Some text"), Utf8.encode(text));
				describe(XXTEA.decrypt(data, Utf8.encode(text)));
			}

			trace("// The wrong key");
			data = XXTEA.encrypt(Utf8.encode("Some text"), key);
			describe(XXTEA.decrypt(data, Utf8.encode("wrong")));

			trace("// There is no data");
			describe(XXTEA.decrypt(new ByteArray(), key));

			trace("// There is something missing");
			data.length = 7;
			describe(XXTEA.decrypt(data, key));
			trace("data: " + data.length, data.position, data.endian);

			trace("// The data is its own key");
			data = XXTEA.encrypt(Utf8.encode("Some text"), key);
			describe(XXTEA.decrypt(data, data));

			trace("// There is no key");
			try {
				describe(XXTEA.decrypt(data, null));
			} catch (error: Error) {
				trace("Error " + error.errorID);
			}

			trace("// The other direction looks the same from outside");
			describe(XXTEA.encrypt(XXTEA.encrypt(Utf8.encode("abcd"), key), key));

			trace("// Nothing but a combination of both");
			describe(Mixer.mix(Utf8.encode("abcd"), key));
		}

		private function describe(data: ByteArray): void {
			if (data == null) {
				trace("null");
			} else {
				trace(data.length + " bytes at " + data.position + ", " + data.endian + ": " + hex(data).substr(0, 40));
			}
		}

		private function hex(data: ByteArray): String {
			var text: String = "";
			for (var i: int = 0; i < data.length; i++) {
				text += (data[i] < 16 ? "0" : "") + data[i].toString(16);
			}
			return text;
		}

		private function isSame(a: ByteArray, b: ByteArray): Boolean {
			if (a.length != b.length) {
				return false;
			}
			for (var i: int = 0; i < a.length; i++) {
				if (a[i] != b[i]) {
					return false;
				}
			}
			return true;
		}
	}
}

import flash.utils.ByteArray;
import flash.utils.Endian;

class Base64 {
	private static const BASE64_CHARS: String = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/=";

	public static function encodeByteArray(data: ByteArray): String {
		var output: String = "";
		var dataBuffer: Array;
		var outputBuffer: Array = new Array(4);
		data.position = 0;
		while (data.bytesAvailable > 0) {
			dataBuffer = new Array();
			for (var i: uint = 0; i < 3 && data.bytesAvailable > 0; i++) {
				dataBuffer[i] = data.readUnsignedByte();
			}
			outputBuffer[0] = (dataBuffer[0] & 0xfc) >> 2;
			outputBuffer[1] = ((dataBuffer[0] & 0x03) << 4) | ((dataBuffer[1]) >> 4);
			outputBuffer[2] = ((dataBuffer[1] & 0x0f) << 2) | ((dataBuffer[2]) >> 6);
			outputBuffer[3] = dataBuffer[2] & 0x3f;
			for (var j: uint = dataBuffer.length; j < 3; j++) {
				outputBuffer[j + 1] = 64;
			}
			for (var k: uint = 0; k < outputBuffer.length; k++) {
				output += BASE64_CHARS.charAt(outputBuffer[k]);
			}
		}
		return output;
	}

	public static function decodeToByteArray(data: String): ByteArray {
		var output: ByteArray = new ByteArray();
		var dataBuffer: Array = new Array(4);
		var outputBuffer: Array = new Array(3);
		for (var i: uint = 0; i < data.length; i += 4) {
			for (var j: uint = 0; j < 4 && i + j < data.length; j++) {
				dataBuffer[j] = BASE64_CHARS.indexOf(data.charAt(i + j));
			}
			outputBuffer[0] = (dataBuffer[0] << 2) + ((dataBuffer[1] & 0x30) >> 4);
			outputBuffer[1] = ((dataBuffer[1] & 0x0f) << 4) + ((dataBuffer[2] & 0x3c) >> 2);
			outputBuffer[2] = ((dataBuffer[2] & 0x03) << 6) + dataBuffer[3];
			for (var k: uint = 0; k < outputBuffer.length; k++) {
				if (dataBuffer[k + 1] == 64) break;
				output.writeByte(outputBuffer[k]);
			}
		}
		output.position = 0;
		return output;
	}
}

class UrlBase64 {
	private static const CHARS: String = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

	public static function decodeToByteArray(data: String): ByteArray {
		var output: ByteArray = new ByteArray();
		var bits: uint = 0;
		var count: int = 0;
		for (var i: int = 0; i < data.length; i++) {
			var value: int = CHARS.indexOf(data.charAt(i));
			if (value < 0) break;
			bits = (bits << 6) | value;
			count += 6;
			if (count >= 8) {
				count -= 8;
				output.writeByte(bits >> count);
			}
		}
		output.position = 0;
		return output;
	}
}

class CountingBase64 {
	public static var count: int = 0;

	public static function decodeToByteArray(data: String): ByteArray {
		count++;
		return Base64.decodeToByteArray(data);
	}
}

class Utf8 {
	public static function encode(text: String): ByteArray {
		var data: ByteArray = new ByteArray();
		data.writeUTFBytes(text);
		return data;
	}
}

class Mixer {
	public static function mix(a: ByteArray, b: ByteArray): ByteArray {
		var result: ByteArray = new ByteArray();
		for (var i: int = 0; i < a.length; i++) {
			result.writeByte(a[i] ^ b[i % b.length]);
		}
		return result;
	}
}

class XXTEA {
	private static const delta: uint = uint(0x9E3779B9);

	private static function LongArrayToByteArray(data: Array, includeLength: Boolean): ByteArray {
		var length: uint = data.length;
		var n: uint = (length - 1) << 2;
		if (includeLength) {
			var m: uint = data[length - 1];
			if ((m < n - 3) || (m > n)) {
				return null;
			}
			n = m;
		}
		var result: ByteArray = new ByteArray();
		result.endian = Endian.LITTLE_ENDIAN;
		for (var i: uint = 0; i < length; i++) {
			result.writeUnsignedInt(data[i]);
		}
		if (includeLength) {
			result.length = n;
			return result;
		} else {
			return result;
		}
	}

	private static function ByteArrayToLongArray(data: ByteArray, includeLength: Boolean): Array {
		var length: uint = data.length;
		var n: uint = length >> 2;
		if (length % 4 > 0) {
			n++;
			data.length += (4 - (length % 4));
		}
		data.endian = Endian.LITTLE_ENDIAN;
		data.position = 0;
		var result: Array = [];
		for (var i: uint = 0; i < n; i++) {
			result[i] = data.readUnsignedInt();
		}
		if (includeLength) {
			result[n] = length;
		}
		data.length = length;
		return result;
	}

	public static function encrypt(data: ByteArray, key: ByteArray): ByteArray {
		if (data.length == 0) {
			return new ByteArray();
		}
		var v: Array = ByteArrayToLongArray(data, true);
		var k: Array = ByteArrayToLongArray(key, false);
		if (k.length < 4) {
			k.length = 4;
		}
		var n: uint = v.length - 1;
		var z: uint = v[n];
		var y: uint = v[0];
		var mx: uint;
		var e: uint;
		var p: uint;
		var q: uint = uint(6 + 52 / (n + 1));
		var sum: uint = 0;
		while (0 < q--) {
			sum = sum + delta;
			e = sum >>> 2 & 3;
			for (p = 0; p < n; p++) {
				y = v[p + 1];
				mx = (z >>> 5 ^ y << 2) + (y >>> 3 ^ z << 4) ^ (sum ^ y) + (k[p & 3 ^ e] ^ z);
				z = v[p] = v[p] + mx;
			}
			y = v[0];
			mx = (z >>> 5 ^ y << 2) + (y >>> 3 ^ z << 4) ^ (sum ^ y) + (k[p & 3 ^ e] ^ z);
			z = v[n] = v[n] + mx;
		}
		return LongArrayToByteArray(v, false);
	}

	public static function decrypt(data: ByteArray, key: ByteArray): ByteArray {
		if (data.length == 0) {
			return new ByteArray();
		}
		var v: Array = ByteArrayToLongArray(data, false);
		var k: Array = ByteArrayToLongArray(key, false);
		if (k.length < 4) {
			k.length = 4;
		}
		var n: uint = v.length - 1;
		var z: uint = v[n - 1];
		var y: uint = v[0];
		var mx: uint;
		var e: uint;
		var p: uint;
		var q: uint = uint(6 + 52 / (n + 1));
		var sum: uint = q * delta;
		while (sum != 0) {
			e = sum >>> 2 & 3;
			for (p = n; p > 0; p--) {
				z = v[p - 1];
				mx = (z >>> 5 ^ y << 2) + (y >>> 3 ^ z << 4) ^ (sum ^ y) + (k[p & 3 ^ e] ^ z);
				y = v[p] = v[p] - mx;
			}
			z = v[n];
			mx = (z >>> 5 ^ y << 2) + (y >>> 3 ^ z << 4) ^ (sum ^ y) + (k[p & 3 ^ e] ^ z);
			y = v[0] = v[0] - mx;
			sum = sum - delta;
		}
		return LongArrayToByteArray(v, true);
	}
}
