//! Where bitmaps have their pixels

use crate::bitmap::bitmap_data::Color;
use ruffle_common::file_store::{self, FileData, Key};
use ruffle_render::bitmap::{Bitmap, BitmapSize, PixelRegion};
use std::borrow::Cow;
use std::ops::{Deref, Range};
use std::rc::Rc;

/// How large a picture in memory can be to get shared, compared to all that has been copied from it so
/// far. It stays there for as long as somebody uses any part of it, and it has to be copied itself if
/// it changes during that time.
const MAX_OVERHEAD: usize = 4;

/// The pixels of a bitmap, as pre-multiplied colors.
///
/// Movies tend to cut a picture into lots of small bitmaps, sometimes again for each object that
/// uses them. So these only get memory of their own once something is about to change them.
#[derive(Clone)]
pub struct Pixels {
    width: u32,
    height: u32,
    storage: Storage,

    /// How many pixels others have got since the last time that these had to be copied.
    copied: usize,
}

#[derive(Clone)]
enum Storage {
    /// One row after the other.
    Own(Vec<Color>),

    /// All of the pixels are the same.
    Plain(Color),

    /// Some of the pixels of a larger picture, or all of them.
    Part {
        picture: Rc<Picture>,

        /// Where the first one is.
        start: usize,

        /// How far it is from one row to the next.
        stride: usize,
    },
}

/// Pixels that don't change any more.
enum Picture {
    Memory(Vec<Color>),

    /// There can be something else after the pixels.
    File {
        data: FileData,
        count: usize,
    },
}

impl Deref for Picture {
    type Target = [Color];

    #[inline]
    fn deref(&self) -> &[Color] {
        match self {
            Self::Memory(pixels) => pixels,
            Self::File { data, count } => Color::slice_from_rgba(&data[..4 * count]),
        }
    }
}

/// What comes after the pixels in the file of a decoded picture: the width, the height, and whether it
/// can be transparent.
type Trailer = [[u8; 4]; 3];

impl Pixels {
    /// Decodes a picture, unless that was done before for the same data. The size decides about whether
    /// to remember the result. Also returns whether the picture can be transparent.
    pub fn decode<E>(
        kind: &str,
        sources: &[&[u8]],
        size: BitmapSize,
        decode: impl FnOnce() -> Result<Bitmap<'static>, E>,
    ) -> Result<(Self, bool), E> {
        let len = 4 * size.width as usize * size.height as usize;
        let key = Key::new(kind, sources, len);
        if let Some(data) = key.as_ref().and_then(file_store::find)
            && let Some(result) = Self::from_file(data)
        {
            return Ok(result);
        }

        let bitmap = decode()?;
        let (width, height) = (bitmap.width(), bitmap.height());
        let transparency = bitmap.format().supports_transparency();
        let pixels: Vec<_> = bitmap.as_colors().map(Color::from).collect();
        drop(bitmap);
        let trailer: Trailer = [width, height, transparency.into()].map(u32::to_le_bytes);
        let contents = [Color::slice_as_rgba(&pixels), trailer.as_flattened()];
        let data = key.and_then(|key| file_store::store(Some(key), &contents));
        Ok(data
            .and_then(Self::from_file)
            .unwrap_or_else(|| (Self::from_vec(width, height, pixels), transparency)))
    }

    /// The opposite of what `decode` does with its result.
    fn from_file(data: FileData) -> Option<(Self, bool)> {
        let (_, trailer) = data.split_last_chunk::<{ size_of::<Trailer>() }>()?;
        let [width, height, transparency] =
            [0, 4, 8].map(|i| u32::from_le_bytes(*trailer[i..].first_chunk().unwrap()));
        let count = width as usize * height as usize;
        if data.len() != 4 * count + trailer.len() {
            return None;
        }
        let storage = Storage::whole(Picture::File { data, count }, width);
        Some((
            Self::with_storage(width, height, storage),
            transparency != 0,
        ))
    }

    pub fn new(width: u32, height: u32, color: Color) -> Self {
        Self::with_storage(width, height, Storage::Plain(color))
    }

    pub fn from_vec(width: u32, height: u32, pixels: Vec<Color>) -> Self {
        Self::with_storage(width, height, Storage::Own(pixels))
    }

    fn with_storage(width: u32, height: u32, storage: Storage) -> Self {
        Self {
            width,
            height,
            storage,
            copied: 0,
        }
    }

    fn len(&self) -> usize {
        self.width as usize * self.height as usize
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    #[inline]
    pub fn get(&self, x: u32, y: u32) -> Color {
        match &self.storage {
            Storage::Own(pixels) => pixels[(x + y * self.width) as usize],
            Storage::Plain(color) => *color,
            Storage::Part {
                picture,
                start,
                stride,
            } => picture[start + x as usize + y as usize * stride],
        }
    }

    /// Returns some of the pixels in a row.
    pub fn row(&self, y: u32, x: Range<u32>) -> Cow<'_, [Color]> {
        let (pixels, start) = match &self.storage {
            Storage::Own(pixels) => (&**pixels, y as usize * self.width as usize),
            Storage::Plain(color) => return Cow::Owned(vec![*color; x.len()]),
            Storage::Part {
                picture,
                start,
                stride,
            } => (&***picture, start + y as usize * stride),
        };
        Cow::Borrowed(&pixels[start + x.start as usize..start + x.end as usize])
    }

    fn rows(&self) -> impl Iterator<Item = Cow<'_, [Color]>> {
        (0..self.height).map(|y| self.row(y, 0..self.width))
    }

    /// Returns all pixels, one row after the other.
    pub fn as_slice(&self) -> Cow<'_, [Color]> {
        match &self.storage {
            Storage::Own(pixels) => Cow::Borrowed(pixels),
            Storage::Plain(color) => Cow::Owned(vec![*color; self.len()]),
            Storage::Part {
                picture,
                start,
                stride,
            } if *stride == self.width as usize => {
                Cow::Borrowed(&picture[*start..*start + self.len()])
            }
            Storage::Part { .. } => {
                let mut pixels = Vec::with_capacity(self.len());
                self.rows().for_each(|row| pixels.extend_from_slice(&row));
                Cow::Owned(pixels)
            }
        }
    }

    pub fn as_rgba(&self) -> Cow<'_, [u8]> {
        match self.as_slice() {
            Cow::Borrowed(pixels) => Cow::Borrowed(Color::slice_as_rgba(pixels)),
            Cow::Owned(pixels) => Cow::Owned(Color::slice_as_rgba(&pixels).to_vec()),
        }
    }

    /// Lets go of the memory for these pixels, if they can be loaded again.
    pub fn release(&self) {
        if let Storage::Part {
            picture,
            start,
            stride,
        } = &self.storage
            && let Picture::File { data, .. } = &**picture
            && let Some(rows) = self.height.checked_sub(1)
        {
            let end = start + rows as usize * stride + self.width as usize;
            data.release(4 * start..4 * end);
        }
    }

    /// Has a file take the place of the memory for these pixels, if there are enough of them.
    pub fn move_to_file(&mut self) {
        if let Storage::Own(pixels) = &self.storage
            && let Some(data) = file_store::store(None, &[Color::slice_as_rgba(pixels)])
        {
            let count = pixels.len();
            self.storage = Storage::whole(Picture::File { data, count }, self.width);
        }
    }

    /// Returns all pixels, one row after the other, to change them.
    #[inline]
    pub fn make_mut(&mut self) -> &mut [Color] {
        if !matches!(self.storage, Storage::Own(_)) {
            self.make_own();
        }
        match &mut self.storage {
            Storage::Own(pixels) => pixels,
            _ => unreachable!("they are its own now"),
        }
    }

    #[cold]
    fn make_own(&mut self) {
        self.copied = 0;
        let len = self.len();
        if let Storage::Part { picture, .. } = &mut self.storage
            && picture.len() == len
            && let Some(Picture::Memory(pixels)) = Rc::get_mut(picture)
        {
            // Nobody else uses the picture any more
            self.storage = Storage::Own(std::mem::take(pixels));
        } else {
            self.storage = Storage::Own(self.as_slice().into_owned());
        }
    }

    pub fn fill(&mut self, color: Color) {
        match &mut self.storage {
            Storage::Own(pixels) => pixels.fill(color),
            storage => *storage = Storage::Plain(color),
        }
    }

    /// Whether nothing has been drawn yet, or everything has been overwritten with a single color.
    pub fn is_plain(&self) -> bool {
        matches!(self.storage, Storage::Plain(_))
    }

    /// Returns a part of the pixels without copying them, unless that isn't worth it.
    pub fn share(&mut self, region: PixelRegion) -> Option<Self> {
        let picture_len = match &self.storage {
            Storage::Own(pixels) => pixels.len(),
            Storage::Plain(_) => 0,
            Storage::Part { picture, .. } => match &**picture {
                Picture::Memory(pixels) => pixels.len(),
                Picture::File { .. } => 0,
            },
        };
        let is_worth_it = picture_len <= MAX_OVERHEAD.saturating_mul(self.copied);
        let len = region.width() as usize * region.height() as usize;
        self.copied = self.copied.saturating_add(len);
        if !is_worth_it {
            return None;
        }

        if let Storage::Own(pixels) = &mut self.storage {
            let picture = Picture::Memory(std::mem::take(pixels));
            self.storage = Storage::whole(picture, self.width);
        }

        let mut storage = self.storage.clone();
        if let Storage::Part { start, stride, .. } = &mut storage {
            *start += region.x_min as usize + region.y_min as usize * *stride;
        }
        Some(Self::with_storage(region.width(), region.height(), storage))
    }
}

impl Storage {
    fn whole(picture: Picture, width: u32) -> Self {
        Self::Part {
            picture: Rc::new(picture),
            start: 0,
            stride: width as usize,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color(value: u8) -> Color {
        Color::rgba(value, value, value, value)
    }

    /// 6 by 4 pixels, with their index as the color.
    fn picture() -> Pixels {
        Pixels::from_vec(6, 4, (0..24).map(color).collect())
    }

    fn values(pixels: &Pixels) -> Vec<u8> {
        pixels.as_slice().iter().map(Color::red).collect()
    }

    fn region(x_min: u32, y_min: u32, x_max: u32, y_max: u32) -> PixelRegion {
        PixelRegion {
            x_min,
            y_min,
            x_max,
            y_max,
        }
    }

    #[test]
    fn shares_parts() {
        let mut picture = picture();
        assert!(picture.share(region(1, 1, 4, 3)).is_none());
        let mut part = picture.share(region(1, 1, 4, 3)).unwrap();
        assert_eq!(values(&part), [7, 8, 9, 13, 14, 15]);
        assert_eq!(part.get(2, 1), color(15));
        assert_eq!(*part.row(1, 1..3), [color(14), color(15)]);
        assert_eq!(part.as_rgba().len(), 24);
        assert_eq!(part.as_rgba()[4..8], [8; 4]);

        // Parts can have parts
        assert!(part.share(region(0, 0, 3, 2)).is_none());
        let part_of_part = part.share(region(1, 0, 3, 2)).unwrap();
        assert_eq!(values(&part_of_part), [8, 9, 14, 15]);

        // Changes only concern one of them
        part.make_mut()[1] = color(99);
        picture.make_mut()[14] = color(88);
        assert_eq!(values(&part), [7, 99, 9, 13, 14, 15]);
        assert_eq!(values(&part_of_part), [8, 9, 14, 15]);
        assert_eq!(picture.get(2, 2), color(88));
        assert_eq!(picture.get(3, 2), color(15));
    }

    #[test]
    fn does_not_keep_large_pictures_for_small_parts() {
        let mut picture = Pixels::from_vec(100, 100, vec![color(1); 10_000]);
        for i in 0..100 {
            let is_shared = picture.share(region(0, 0, 10, 10)).is_some();
            assert_eq!(is_shared, i >= 25);
        }

        // If the picture changes while it's shared, it starts all over
        let _part = picture.share(region(0, 0, 10, 10));
        picture.make_mut()[0] = color(2);
        assert!(picture.share(region(0, 0, 10, 10)).is_none());
    }

    #[cfg(feature = "file_store")]
    #[test]
    fn keeps_pictures_in_files() {
        use ruffle_render::bitmap::BitmapFormat;
        use std::convert::Infallible;

        let folder = std::env::temp_dir().join(format!("pixels-{}", std::process::id()));
        file_store::set_folder(&folder).unwrap();

        // The values are the same in each column
        let (width, height) = (200, 100);
        let size = BitmapSize { width, height };
        let decode = |format, bytes| {
            let row = (0..200).flat_map(|x| [x; 4].into_iter().take(bytes));
            let data: Vec<u8> = row.cycle().take(200 * 100 * bytes).collect();
            Ok::<_, Infallible>(Bitmap::new(width, height, format, data))
        };
        let is_file = |pixels: &Pixels| match &pixels.storage {
            Storage::Part { picture, .. } => matches!(**picture, Picture::File { .. }),
            _ => false,
        };

        let Ok((opaque, is_transparent)) =
            Pixels::decode("test", &[b"1"], size, || decode(BitmapFormat::Rgb, 3));
        assert!(is_file(&opaque) && !is_transparent);
        assert_eq!(opaque.get(7, 99), Color::rgba(7, 7, 7, 255));
        let Ok((mut pixels, is_transparent)) =
            Pixels::decode("test", &[b"2"], size, || decode(BitmapFormat::Rgba, 4));
        assert!(is_file(&pixels) && is_transparent);

        // The second time, it isn't decoded again
        let result = Pixels::decode("test", &[b"2"], size, || Err("not found"));
        let (second, is_transparent) = result.unwrap();
        assert_eq!((second.width(), second.height()), (width, height));
        assert!(is_file(&second) && is_transparent);
        assert_eq!(second.as_slice(), pixels.as_slice());

        // Parts don't need any memory, so they are always shared
        let part = pixels.share(region(10, 98, 13, 100)).unwrap();
        assert_eq!(values(&part), [10, 11, 12, 10, 11, 12]);
        part.release();
        pixels.release();
        assert_eq!(values(&part), [10, 11, 12, 10, 11, 12]);

        // Changes don't get into the file
        pixels.make_mut()[10] = color(99);
        assert!(!is_file(&pixels));
        assert_eq!(pixels.get(10, 0), color(99));
        assert_eq!(second.get(10, 0), color(10));

        pixels.move_to_file();
        assert!(is_file(&pixels));
        assert_eq!(pixels.get(10, 0), color(99));
        assert_eq!(pixels.get(11, 99), color(11));
        pixels.make_mut()[11] = color(98);
        assert_eq!(values(&pixels)[9..13], [9, 99, 98, 12]);

        // Small ones stay in memory
        let mut small = picture();
        small.move_to_file();
        assert!(!is_file(&small));

        drop((opaque, second, pixels));
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn plain_colors() {
        let mut pixels = Pixels::new(3, 2, color(5));
        assert!(pixels.is_plain());
        assert_eq!(pixels.get(2, 1), color(5));
        assert_eq!(values(&pixels), [5; 6]);
        assert_eq!(*pixels.as_rgba(), [5; 24]);
        assert_eq!(*pixels.row(1, 1..3), [color(5); 2]);

        pixels.make_mut()[4] = color(7);
        assert!(!pixels.is_plain());
        assert_eq!(values(&pixels), [5, 5, 5, 5, 7, 5]);
        pixels.fill(color(6));
        assert_eq!(values(&pixels), [6; 6]);
    }
}
