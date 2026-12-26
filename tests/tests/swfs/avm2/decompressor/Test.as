package {
	import flash.display.MovieClip;
	import flash.utils.ByteArray;

	// Decompresses data in ActionScript, in ways that can or can't be done natively without anybody noticing.
	public class Test extends MovieClip {
		public function Test() {
			var text: ByteArray = new ByteArray();
			for (var i: int = 0; i < 400; i++) {
				text.writeUTFBytes("Line " + (i * i % 97) + "\n");
			}
			var noise: ByteArray = new ByteArray();
			var seed: uint = 1;
			for (i = 0; i < 3000; i++) {
				seed = (seed * 1103515245 + 12345) & 0x7FFFFFFF;
				noise.writeByte(seed >> 16);
			}
			var few: ByteArray = new ByteArray();
			few.writeUTFBytes("abcabcabcabc");

			var many: ByteArray = new ByteArray();
			for (i = 0; i < 20; i++) {
				many.writeBytes(noise);
				many.writeBytes(text);
				many.writeUnsignedInt(i * i);
			}

			trace("// It does what it should");
			var inflater: Inflater = new Inflater();
			for each (var content: ByteArray in [text, noise, few, new ByteArray(), many, text]) {
				decompress(inflater, compress(content), content);
			}

			trace("// The next one needs a new object");
			decompress(new Inflater(), compress(text), text);

			trace("// Something follows the data");
			var data: ByteArray = compress(text);
			data.position = data.length;
			data.writeUTFBytes("more");
			data.position = 3;
			decompress(inflater, data, text);
			trace("position: " + data.position);

			trace("// There is something in the output already");
			var output: ByteArray = new ByteArray();
			output.writeUTFBytes("before ");
			inflater.setInput(compress(few));
			trace(inflater.inflate(output));
			trace(output.toString(), output.position);

			trace("// The output is kept");
			output = new ByteArray();
			output.position = 5;
			trace(inflater.inflate(output), output.length, output.position);

			trace("// The data ends too early");
			data = compress(text);
			data.length = data.length / 2;
			decompress(inflater, data, text);

			trace("// The data is wrong");
			data = new ByteArray();
			data.writeUTFBytes("This isn't compressed");
			decompress(inflater, data, text);
			decompress(inflater, compress(few), few);

			trace("// There is no data");
			inflater.setInput(null);
			try {
				trace(inflater.inflate(new ByteArray()));
			} catch (error: Error) {
				trace("Error " + error.errorID);
			}

			trace("// It keeps count");
			var counting: CountingInflater = new CountingInflater();
			for (i = 0; i < 3; i++) {
				decompress(counting, compress(few), few);
				trace("count: " + counting.count);
			}

			trace("// It counts all of them together");
			var sharing: SharingInflater = new SharingInflater();
			for (i = 0; i < 3; i++) {
				decompress(sharing, compress(few), few);
				trace("count: " + SharingInflater.count);
			}

			trace("// It adds a byte");
			var padding: PaddingInflater = new PaddingInflater();
			decompress(padding, compress(few), few);
			decompress(padding, compress(text), text);

			trace("// It returns the length");
			var measuring: MeasuringInflater = new MeasuringInflater();
			decompress(measuring, compress(few), few);
			decompress(measuring, compress(text), text);

			trace("// It moves the position of the data");
			var moving: MovingInflater = new MovingInflater();
			data = compress(few);
			decompress(moving, data, few);
			trace("position: " + data.position);
			data = compress(few);
			decompress(moving, data, few);
			trace("position: " + data.position);
		}

		private function compress(content: ByteArray): ByteArray {
			var data: ByteArray = new ByteArray();
			data.writeBytes(content);
			data.deflate();
			data.position = 0;
			return data;
		}

		private function decompress(inflater: Inflater, data: ByteArray, content: ByteArray): void {
			var output: ByteArray = new ByteArray();
			inflater.setInput(data);
			try {
				var result: int = inflater.inflate(output);
			} catch (error: Error) {
				trace("Error: " + error.message);
				return;
			}
			var difference: int = 0;
			while (difference < content.length && content[difference] == output[difference]) {
				difference++;
			}
			var isRight: Boolean = difference == content.length && output.length == content.length;
			trace(result, output.length, output.position, isRight ? "right" : "different at " + difference);
		}
	}
}

import flash.events.EventDispatcher;
import flash.utils.ByteArray;

class Inflater extends EventDispatcher {
	private static const LENGTHS: Array = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
	private static const LENGTH_BITS: Array = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
	private static const DISTANCES: Array = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
	private static const DISTANCE_BITS: Array = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
	private static const ORDER: Array = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

	private var data: ByteArray;
	private var next: uint;
	private var buffer: int;
	private var available: int;
	private var literals: Object;
	private var distances: Object;

	public function setInput(data: ByteArray): void {
		this.data = data;
	}

	public function inflate(output: ByteArray): uint {
		next = buffer = available = 0;
		do {
			var isLast: int = read(1);
			switch (read(2)) {
				case 0:
					copy(output);
					break;
				case 1:
					useFixedCodes();
					decodeBlock(output);
					break;
				case 2:
					readCodes();
					decodeBlock(output);
					break;
				default:
					throw new Error("There is no such kind of block");
			}
		} while (!isLast);
		return 0;
	}

	private function read(count: int): int {
		while (available < count) {
			if (next == data.length) {
				throw new Error("The data ends too early");
			}
			buffer |= data[next++] << available;
			available += 8;
		}
		var value: int = buffer & (1 << count) - 1;
		buffer >>= count;
		available -= count;
		return value;
	}

	private function copy(output: ByteArray): void {
		buffer = available = 0;
		var length: int = read(16);
		if (length != (~read(16) & 0xFFFF)) {
			throw new Error("The length is wrong");
		}
		while (length--) {
			output[output.length] = read(8);
		}
	}

	private function decodeBlock(output: ByteArray): void {
		while (true) {
			var symbol: int = decode(literals);
			if (symbol < 256) {
				output[output.length] = symbol;
			} else if (symbol == 256) {
				return;
			} else {
				symbol -= 257;
				var length: int = LENGTHS[symbol] + read(LENGTH_BITS[symbol]);
				symbol = decode(distances);
				var distance: uint = DISTANCES[symbol] + read(DISTANCE_BITS[symbol]);
				if (distance > output.length) {
					throw new Error("The distance is too large");
				}
				while (length--) {
					output[output.length] = output[output.length - distance];
				}
			}
		}
	}

	private function decode(codes: Object): int {
		var code: int = 0;
		var first: int = 0;
		var index: int = 0;
		for (var length: int = 1; length <= 15; length++) {
			code |= read(1);
			var count: int = codes["count"][length];
			if (code < first + count) {
				return codes["symbol"][index + (code - first)];
			}
			index += count;
			first += count;
			first <<= 1;
			code <<= 1;
		}
		throw new Error("There is no such code");
	}

	private function makeCodes(lengths: Array): Object {
		var codes: Object = {"count": [], "symbol": []};
		var offsets: Array = [];
		for (var i: int = 0; i <= 15; i++) {
			codes["count"][i] = 0;
		}
		for (i = 0; i < lengths.length; i++) {
			codes["count"][lengths[i]]++;
		}
		codes["count"][0] = 0;
		offsets[1] = 0;
		for (i = 1; i < 15; i++) {
			offsets[i + 1] = offsets[i] + codes["count"][i];
		}
		for (i = 0; i < lengths.length; i++) {
			if (lengths[i] != 0) {
				codes["symbol"][offsets[lengths[i]]++] = i;
			}
		}
		return codes;
	}

	private function useFixedCodes(): void {
		var lengths: Array = [];
		for (var i: int = 0; i < 288; i++) {
			lengths[i] = i < 144 ? 8 : i < 256 ? 9 : i < 280 ? 7 : 8;
		}
		literals = makeCodes(lengths);
		lengths = [];
		for (i = 0; i < 30; i++) {
			lengths[i] = 5;
		}
		distances = makeCodes(lengths);
	}

	private function readCodes(): void {
		var literalCount: int = read(5) + 257;
		var distanceCount: int = read(5) + 1;
		var lengthCount: int = read(4) + 4;
		var lengths: Array = [];
		for (var i: int = 0; i < 19; i++) {
			lengths[ORDER[i]] = i < lengthCount ? read(3) : 0;
		}
		literals = makeCodes(lengths);
		lengths = [];
		while (lengths.length < literalCount + distanceCount) {
			var symbol: int = decode(literals);
			if (symbol < 16) {
				lengths.push(symbol);
				continue;
			}
			var length: int = symbol == 16 ? lengths[lengths.length - 1] : 0;
			var count: int = symbol == 16 ? 3 + read(2) : symbol == 17 ? 3 + read(3) : 11 + read(7);
			while (count--) {
				lengths.push(length);
			}
		}
		literals = makeCodes(lengths.slice(0, literalCount));
		distances = makeCodes(lengths.slice(literalCount));
	}
}

class CountingInflater extends Inflater {
	public var count: int;

	override public function inflate(output: ByteArray): uint {
		count++;
		return super.inflate(output);
	}
}

class SharingInflater extends Inflater {
	public static var count: int;

	override public function inflate(output: ByteArray): uint {
		count++;
		return super.inflate(output);
	}
}

class PaddingInflater extends Inflater {
	override public function inflate(output: ByteArray): uint {
		var result: uint = super.inflate(output);
		output.length++;
		return result;
	}
}

class MeasuringInflater extends Inflater {
	override public function inflate(output: ByteArray): uint {
		super.inflate(output);
		return output.length;
	}
}

class MovingInflater extends Inflater {
	private var input: ByteArray;

	override public function setInput(data: ByteArray): void {
		input = data;
		super.setInput(data);
	}

	override public function inflate(output: ByteArray): uint {
		var result: uint = super.inflate(output);
		input.position = input.length;
		return result;
	}
}
