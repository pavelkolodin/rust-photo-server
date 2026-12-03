# Как лить бекапы фоток с телефона на домашний linux NAS

Кратко: накатить debian 13 на лишний системник, подключить туда диск с шифрованым ZFS и лить фотогалерею с Android-мобилы через rsync используя Termix на Android. Это максимально быстро и надёжно без новомодных велосипедных костылей типа Synching, пытающихся переизобрести rsync.

## Накат debian 13
Все команды далее записаны без "sudo", предполагая для простоты что вы входите как root.

### Найти старый сервер
4...1024 GiB RAM, небольшой 16 гиговый загрузочный NVME (хоть intel optane M10 nvme), пустой SATA HDD для фоток.

### Накатить debian 13
Почему именно debian? Потому что дефолтная OS и на каждом столбе про неё написано, а ничего специфического от сервера не нужно
Найти .iso файл debian 13 и через загрузочную флешку накатить его на сервер.
```
sudo dd if=debian-13.x.x-amd64-netinst.iso of=/dev/sd_YOUR_USB_FLASH bs=4M status=progress conv=fsync
sync
```

### Заставить сервер получать IP по dhcp
По-умолчанию он даже это не умеет. Сконфигурим сеть дедовским способом через systemd, модные NetworkManager не нужны совсем для этой задачи.

- /etc/systemd/network/20-wired.network:
```
[Match]
Name=enp2s0 # имя твоего интерфейса

[Network]
DHCP=ipv4
# раскомментровать если DNS по DHCP получать всё-таки ХОТИМ (читать далее)
#[DHCPv4]
#UseDNS=no
#[IPv6AcceptRA]
#UseDNS=no
```
- Сделать такое:
```
systemctl disable --now networking
systemctl disable --now NetworkManager
systemctl enable --now systemd-networkd
```
- /etc/resolv.conf:
```
nameserver 8.8.8.8
nameserver 77.88.8.8
nameserver 1.1.1.1
```
- Если хочется DNS получать по DHCP, а не пользоваться 8.8.8.8 прибитым навсегда (который ещё и забанить могут как вражескую):
```
apt update && apt install -y systemd-resolved
rm /etc/resolv.conf
ln -sf /run/systemd/resolve/stub-resolv.conf /etc/resolv.conf
```
### Добавить официальные репы в /etc/apt/sources.list:
Новое содержимое /etc/apt/sources.list:
```
deb http://deb.debian.org/debian trixie main contrib non-free-firmware
deb http://deb.debian.org/debian-security trixie-security main contrib non-free-firmware
deb http://deb.debian.org/debian trixie-updates main contrib non-free-firmware
```

### Поставим sshd и настроим:
```
apt update && apt install -y openssh-server
```
Пустим root по паролю через sshd для простоты. Как сделать правильно и безопасно читайте в гугле.
Обеспечьте наличие такой строки в /etc/ssh/sshd_config:
```
PermitRootLogin yes
```

Перезапустите sshd:
```
sudo systemctl restart ssh
```
Далее можно убрать монитор на полку и продолжить удалённо. Перезагрузите сервак для тестирования поднимаемости и доступности по сети. Как узнать какой у него IP-адрес? Пойти в админку роутера в раздел IP -> DHCP -> DHCP Leases и посмотреть что этому дебиану выдано там наверное.

### Создадим user1 и user2 для двух разных пользователей этого NAS

```
useradd -m -s /bin/bash -p "$(openssl passwd -6 'pass123')" user1
useradd -m -s /bin/bash -p "$(openssl passwd -6 'pass444')" user2
```

## Создать ZFS на нашем подопытном свободном HDD диске

Мы хотим отдать целый HDD под шифрованный ZFS, а ключ шифрования держать во временном файле в RAM, кладя его туда каждый раз руками при старте NAS. Подразумевается, что нигде на вашем NAS не будет лежать этот ключ: после старта NAS вы будете каким-то хитрым способом приносить ключ на ramdisk/tmpfs файловую систему /tmp/ и он будет использоваться до следующего выключения. Шифрование нужно, чтобы потом продать этот диск на авито и враг не прочитал фотки. Хотя кому вы там нужны. Можно проще: пускай ключ лежит на загрузочном nvme, главное оба диска не продавать вместе.

Нюанс: установка zfs на debian 13 может быть связана с установкой нового ядра, хидеров ядра, подписыванием модулей ядра для Secure Boot и загрузка этого ключа в UEFI BIOS вашей матери: в общем, на этом шаге возможно вы умрёте, потому что ZFS является некоторой жестью по юридическим причинам.

```
apt update
apt install -y zfsutils-linux gdisk
wipefs -a /dev/sda
sgdisk --zap-all /dev/sda
```
Создадим ключ шифрования для ZFS. Эксперты наверное скажут, что /dev/urandom - для лохов, но в целом вам надо 32 ДОСТАТОЧНО РАНДОМНЫХ байта положить в /tmp/key123.data и можете сделать это другим, более гениальным способом:
```
dd if=/dev/urandom of=/tmp/key123.data bs=32 count=1
```
Файл /tmp/key123.data забекапить в три разных места и никому не показывать. Потеря этого файла - потеря всего HDD с фотками навсегда.

Для хранения фото и видео в одном каталоге в огромных количествах критически важно отключить запись времени доступа (atime=off), включить продвинутое кэширование метаданных (dnodesize=auto) и использовать размер блока recordsize=1M (для фото и видео это дает максимальную скорость и минимум фрагментации). mountpoint=none для корневого пула — хорошая практика, чтобы управлять монтированием через дочерние датасеты.
Создайте пул (назовем его mediapool) на весь диск /dev/sda:
```
zpool create -f \
  -o ashift=12 \
  -O encryption=aes-256-gcm \
  -O keyformat=raw \
  -O keylocation=file:///tmp/key123.data \
  -O compression=lz4 \
  -O atime=off \
  -O xattr=sa \
  -O dnodesize=auto \
  -O recordsize=1M \
  -O mountpoint=none \
  mediapool /dev/sda
```
Создайте датасет "photos" с точкой монтирования /tmp/mount:
```
mkdir /tmp/mount
zfs create -o mountpoint=/tmp/mount mediapool/photos
```

Создадим каталоги для 2 разных пользователей:
```
mkdir -p /tmp/mount/phone1 /tmp/mount/phone2
chown -R user1:user1 /tmp/mount/phone1
chown -R user2:user2 /tmp/mount/phone2
```

### Работа с ZFS потом

Ранмонтирование:
```
zfs unmount mediapool/photos
zfs unload-key mediapool
```

Монтирование:
1. Положить файл key123.data в /tmp/key123.data
2. Если пул не виден в zpool status, импортируйте его без монтирования
```
zpool import -N mediapool
```
3. Загрузите ключ и смонтируйте:
Ключ будет браться по пути, указанному на этапе создания пула (zpool create ... - см выше)
```
zfs load-key mediapool
zfs mount mediapool/photos
```
(Опционально: после выполнения zfs load-key файл /tmp/key123.data можно сразу удалить — ключ уже загружен в ядро до момента unload-key или перезагрузки).

Если ключ переехал, то load-key меняется:
```
zfs load-key -L file:///media/usb/mykey.data mediapool
```

Если старый ключ скомпрометирован, вы можете сгенерировать новый 32-байтный файл и перешифровать только мастер-ключ пула (8 ТБ данных при этом не перезаписываются, операция занимает долю секунды):
```
zfs change-key -o keylocation=file:///mnt/ramdisk/new_key.data mediapool
```

## Накат всего необходимого на Android:
Для синхронизации по rsync поверх SSH без костылей лучше всего подходят два приложения (оба доступны в Google Play и F-Droid):
1. Round Sync (современный форк RCX / rclone для Android) — работает через SFTP/SSH.
2. Syncopoli или Termux — классический нативный rsync.

### Поставьте Termux
Максимальная надежность и скорость на десятках тысяч файлов.
Поставить можно через F-Droid или из Github взять
Внутри Termux:
```
pkg update && pkg install openssh rsync
termux-setup-storage
ssh-keygen -t ed25519
```
### Скопировать ключи на сервер
Скопируйте публичный ключ (сгенерированный на шаге `ssh-keygen -t ed25519`) на сервер Debian (ssh-copy-id user1@SERVER_IP), чтобы не вводить пароль.

### Начать аццкий залив всех фоток из галереи
```
termux-wake-lock
rsync -avh --progress --ignore-existing ~/storage/dcim/Camera/ user1@SERVER_IP:/tmp/mount/phone1/
```

Первая `termux-wake-lock` заменяется на другое: смахните шторку уведомлений Android и в уведомлении от Termux нажмите кнопку Acquire wakelock - в целом это нужно, чтобы при засыпании телефона Termux/rsync продолжали неистово тратить процессор и радиомодули на себя, иначе закачка может прерваться. Для надежности в настройках Android (Приложения -> Termux -> Батарея) выберите режим «Без ограничений» (Unrestricted), чтобы система не убила приложение при нехватке памяти. Когда rsync закончит работу, можно выполнить termux-wake-unlock (или закрыть Termux), чтобы телефон снова мог экономить батарею.









