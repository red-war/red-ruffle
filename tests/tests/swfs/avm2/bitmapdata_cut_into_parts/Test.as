package {
	import flash.display.BitmapData;
	import flash.display.MovieClip;
	import flash.geom.ColorTransform;
	import flash.geom.Point;
	import flash.geom.Rectangle;

	// Cuts pictures into many bitmaps and changes some of them, which must not have an effect on any other.
	public class Test extends MovieClip {
		private static const SIZE: int = 8;
		private static const COUNT: int = 12;

		public function Test() {
			trace("// Parts of a picture");
			var picture: BitmapData = makePicture(true);
			var parts: Array = cut(picture, true);
			report(picture, parts);

			trace("// The picture changes");
			picture.setPixel32(6 * SIZE + 1, 1, 0xFF123456);
			report(picture, parts);
			picture.fillRect(new Rectangle(0, 0, COUNT * SIZE, 3), 0x80FF0000);
			report(picture, parts);

			trace("// Some of the parts change");
			parts[5].setPixel32(2, 2, 0xFF654321);
			parts[6].fillRect(new Rectangle(1, 1, 3, 3), 0xFF00FF00);
			parts[7].fillRect(parts[7].rect, 0x400000FF);
			parts[8].colorTransform(parts[8].rect, new ColorTransform(0.5, 1, 1, 1, 0, 20));
			parts[9].scroll(2, 1);
			parts[10].floodFill(0, 0, 0xFFFFFFFF);
			parts[11].copyPixels(parts[11], new Rectangle(0, 0, 4, 4), new Point(3, 3));
			report(picture, parts);

			trace("// Parts of a part");
			var strip: BitmapData = new BitmapData(4 * SIZE, SIZE, true, 0);
			for (var i: int = 0; i < 6; i++) {
				strip = new BitmapData(4 * SIZE, SIZE, true, 0);
				strip.copyPixels(picture, new Rectangle(2 * SIZE, 0, 4 * SIZE, SIZE), new Point());
			}
			var smaller: Array = cut(strip, true);
			report(strip, smaller);
			smaller[2].setPixel32(0, 0, 0xFFABCDEF);
			strip.setPixel32(0, 0, 0xFFFEDCBA);
			report(strip, smaller);

			trace("// The picture is gone");
			strip.dispose();
			picture.dispose();
			trace(describe(parts), describe(smaller));

			trace("// Without transparency");
			picture = makePicture(false);
			parts = cut(picture, false);
			report(picture, parts);
			parts = cut(picture, true);
			picture.fillRect(picture.rect, 0x123456);
			report(picture, parts);
			picture = makePicture(true);
			parts = cut(picture, false);
			report(picture, parts);

			trace("// Parts that don't fill all of a bitmap");
			parts = [];
			for (i = 0; i < 8; i++) {
				var part: BitmapData = new BitmapData(SIZE, SIZE, true, 0x80808080);
				part.copyPixels(picture, new Rectangle(i * SIZE - 2, 1, SIZE, SIZE), new Point(0, i % 2));
				parts.push(part);
			}
			report(picture, parts);

			trace("// Parts on top of something else");
			for (i = 0; i < 8; i++) {
				parts[i].copyPixels(picture, new Rectangle(i * SIZE, 0, SIZE, SIZE), new Point(), null, null, i % 2 == 0);
			}
			report(picture, parts);

			trace("// Other ways to look at parts");
			parts = cut(picture, true);
			trace(parts[7].getPixel(1, 2).toString(16), parts[7].getPixel32(1, 2).toString(16));
			trace(parts[7].getPixels(parts[7].rect).length, parts[7].getVector(new Rectangle(2, 3, 2, 2)));
			trace(parts[7].compare(parts[7].clone()), sum(parts[7].compare(parts[8]) as BitmapData));
			trace(parts[7].getColorBoundsRect(0xFF000000, 0xFF000000), parts[7].histogram()[3][255]);
			trace(parts[7].hitTest(new Point(), 128, parts[8], new Point(3, 3), 128));
			var copy: BitmapData = parts[7].clone();
			copy.setPixel32(0, 0, 0);
			trace(sum(copy), sum(parts[7]));
			var canvas: BitmapData = new BitmapData(3 * SIZE, 2 * SIZE, true, 0xFF202020);
			for (i = 0; i < 6; i++) {
				canvas.copyPixels(parts[i + 6], parts[i + 6].rect, new Point(i % 3 * SIZE, int(i / 3) * SIZE), null, null, true);
			}
			trace(sum(canvas));
			canvas.copyChannel(parts[7], parts[7].rect, new Point(2, 2), 1, 2);
			canvas.merge(parts[8], parts[8].rect, new Point(5, 5), 100, 150, 200, 250);
			trace(sum(canvas), describe(parts));

			trace("// Parts of an empty bitmap");
			var empty: BitmapData = new BitmapData(COUNT * SIZE, SIZE, true, 0x80FF8040);
			parts = cut(empty, true);
			report(empty, parts);
			empty.setPixel32(50, 0, 0xFFFFFFFF);
			parts[3].setPixel32(0, 0, 0);
			report(empty, parts);
			canvas.copyPixels(new BitmapData(5, 5, true, 0), new Rectangle(0, 0, 5, 5), new Point(1, 1));
			trace(sum(canvas));

			trace("// Tiny parts");
			picture = new BitmapData(200, 200, true, 0);
			for (i = 0; i < 200; i++) {
				picture.setPixel32(i, i, 0xFF000000 | i * 1000);
			}
			for (i = 0; i < 10; i++) {
				part = new BitmapData(5, 5, true, 0);
				part.copyPixels(picture, new Rectangle(i * 20, i * 20, 5, 5), new Point());
				parts[i] = part;
			}
			report(picture, parts);
		}

		private function makePicture(isTransparent: Boolean): BitmapData {
			var picture: BitmapData = new BitmapData(COUNT * SIZE, SIZE, isTransparent, 0);
			for (var y: int = 0; y < SIZE; y++) {
				for (var x: int = 0; x < COUNT * SIZE; x++) {
					var alpha: uint = (x + y) % 5 == 0 ? 0 : (x * y) % 3 == 0 ? 0x80 : 0xFF;
					picture.setPixel32(x, y, alpha << 24 | x * 2 << 16 | y * 30 << 8 | (x * y & 0xFF));
				}
			}
			return picture;
		}

		private function cut(picture: BitmapData, isTransparent: Boolean): Array {
			var parts: Array = [];
			for (var x: int = 0; x < picture.width; x += SIZE) {
				var part: BitmapData = new BitmapData(SIZE, SIZE, isTransparent, 0);
				part.copyPixels(picture, new Rectangle(x, 0, SIZE, SIZE), new Point());
				parts.push(part);
			}
			return parts;
		}

		private function report(picture: BitmapData, parts: Array): void {
			trace(sum(picture) + ": " + describe(parts));
		}

		private function describe(parts: Array): String {
			return parts.map(function (part: BitmapData, ...rest): String {
				return sum(part);
			}).join(" ");
		}

		private function sum(bitmap: BitmapData): String {
			var result: uint = 0;
			for (var y: int = 0; y < bitmap.height; y++) {
				for (var x: int = 0; x < bitmap.width; x++) {
					result = (result * 31 + bitmap.getPixel32(x, y)) & 0xFFFFFF;
				}
			}
			return result.toString(16);
		}
	}
}
