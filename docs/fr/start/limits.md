---
title: Limites
description: Barking est un prototype. Ce qu'il protège aujourd'hui, ce que les relais et Apple voient encore, et ce qui manque.
---

Barking est un prototype. Avant de vous en servir, sachez ce qu'il protège et ce qu'il ne protège pas.

> [!WARNING]
> Barking n'a fait l'objet d'aucun audit externe. Les relais voient l'adresse IP des clients qui s'y connectent. Ne vous en servez pas pour des communications sensibles.

## Ce qui est protégé

- **Le contenu de vos messages.** Seuls les appareils des deux correspondants peuvent le déchiffrer. Les sessions s'ouvrent par PQXDH (X25519 et ML-KEM-768), puis passent par un Double Ratchet. Les connexions aux relais utilisent le groupe TLS hybride `X25519MLKEM768`, et les premiers messages comme les jetons de réveil sont eux aussi scellés avec X25519 et ML-KEM-768. Les signatures et le ratchet lui-même ne sont pas post-quantiques.
- **Votre identité, vis-à-vis des relais.** Un paquet ne porte pas l'identité de l'expéditeur, et la boîte aux lettres d'une conversation change chaque jour et ne peut être calculée que par les deux correspondants : un relais n'y apprend ni votre nom ni votre empreinte.
- **Vos données au repos.** Chaque appareil range ses données dans une base SQLCipher chiffrée. Le client en ligne de commande dérive sa clé de votre phrase de passe (Argon2id) ; l'app iPhone garde la sienne dans le trousseau, enveloppée par la Secure Enclave quand le téléphone en a une.

## Ce que voit un relais

Un relais stocke et distribue des paquets. Il ne peut pas les lire, mais il voit :

- **votre adresse IP**, tant que vous êtes connecté ;
- **l'en-tête en clair de chaque paquet** : sa nature (message ou accusé de réception), sa taille (l'une des trois : 245 octets, 1 Kio ou 16 Kio), un nombre de sauts, un identifiant de paquet, la boîte aux lettres et la date d'expiration ;
- **les boîtes aux lettres que vous lui demandez**, et à quel moment ;
- **l'adresse IP qui dépose un paquet dans une boîte aux lettres, et celle qui vient le chercher** : un relais responsable de la boîte d'une conversation peut relier les deux adresses, et donc savoir qu'elles sont en contact ;
- **le lien entre un message et son accusé de réception** : l'accusé réutilise la boîte aux lettres du message et révèle le secret dont dérive son identifiant ;
- **un premier message** : il va dans une boîte d'introduction dérivée des clés publiques du destinataire. Quiconque détient la carte de contact du destinataire peut savoir qu'un premier message attend cette personne.

À partir de l'adresse IP et des boîtes aux lettres demandées ensemble, un relais peut aussi deviner que certaines boîtes appartiennent à la même personne. Un client continue de demander chaque boîte quotidienne pendant 10 jours (les 8 jours précédents, le jour même et le lendemain) : ces recoupements restent possibles pendant toute cette période, pas seulement une journée.

Le logiciel relais (`barking-node`) n'écrit jamais d'adresse IP dans ses journaux. Le relais de quelqu'un d'autre peut faire tourner un logiciel modifié : vous ne pouvez pas vérifier ce qu'il garde.

## Ce que voit Apple avec les notifications

Pour réveiller un iPhone à l'arrivée d'un message, l'app dépose un jeton de réveil scellé sur le relais qui tient sa boîte aux lettres. Ce relais ne peut pas l'ouvrir : seul le relais de push (`barking-push`) le peut. Quand un paquet arrive, le relais de push demande au service de notifications d'Apple (APNs) de réveiller le téléphone.

- **Apple** voit que votre appareil est réveillé, quand, et si c'est pour un message ou un accusé de réception. La notification ne contient rien du message : le téléphone va le chercher et le déchiffre lui-même.
- **Le relais de push** voit le jeton de notification de votre appareil, quand il est réveillé, et si c'est pour un message ou un accusé de réception. Il ne stocke rien.

L'app fonctionne sans notifications : elle récupère alors les messages quand elle est ouverte, et quand iOS lui accorde une actualisation en arrière-plan.

## Ce que voit GitHub, quand aucun relais ne répond

Quand aucun relais ne répond, un client peut télécharger une liste signée de relais sur www.nakocorp.com. GitHub, qui héberge le site, voit alors votre adresse IP et peut en déduire que vous utilisez Barking. Vous pouvez désactiver ce téléchargement. Cette version ne le fait pas encore : elle ne fait confiance à aucun signataire. Voir [Sécurité](../security/index.md#la-liste-de-relais-signée).

## Ce que voit Klipy, si vous activez les médias

- **Les GIF, stickers, clips et mèmes** (iPhone) viennent de Klipy et sont désactivés par défaut. Une fois activés, Klipy voit votre adresse IP, vos recherches, et les éléments que vous envoyez et affichez. Voir [Sécurité](../security/index.md#gif-stickers-clips-et-mèmes-iphone-désactivés-par-défaut).

## Ce que coûtent les mesures anti-abus

Le signalement, l'exclusion, le timbre d'identité et l'admission aux relais permettent à NakoCorp d'agir contre les abus sans lire vos conversations. Ils coûtent huit choses :

- **Le déni.** Chaque message porte l'engagement signé de son expéditeur (le cachet). Qui reçoit un message détient une preuve, transmissible à n'importe qui, que vous l'avez écrit.
- **Un pouvoir central.** NakoCorp peut couper une identité de tous les utilisateurs de l'app officielle. Le bulletin est public, son historique aussi, et une exclusion se conteste.
- **Une clé en ligne.** Le bulletin est signé dans la chaîne de publication du site de NakoCorp. Qui compromet ce dépôt ou sa CI peut exclure n'importe qui jusqu'au retrait de la clé ; une clé de réserve hors ligne et l'historique public limitent les dégâts.
- **Des identifiants publiés.** Le bulletin publie un haché par identité exclue : qui connaît une empreinte peut savoir si elle est exclue.
- **Un coût d'entrée.** Environ une minute de calcul sur le téléphone avant que la première demande de contact parte.
- **Un service central en ligne.** À partir du protocole 9, l'app demande chaque jour des jetons au guichet d'admission de NakoCorp. Le guichet voit quelles identités sont actives chaque jour, depuis quel appareil, le nom de cet appareil et, par tranches de 128 paquets, combien elles envoient. Il ne voit ni adresse ni contact. Un lot coûte au téléphone 1 à 2 secondes et 67 Ko de données environ, mesuré sur un iPhone 13 Pro. Voir [Admission](../server/admission.md).
- **Un point de panne.** Si le guichet est arrêté plus d'un jour, les envois s'arrêtent jusqu'à ce que NakoCorp signe l'interrupteur d'ouverture du bulletin, ou 14 jours au plus sans cela.
- **De la taille.** Chaque message pèse 80 octets de plus (le cachet), et chaque paquet qu'un relais stocke 354 octets de plus (la preuve d'admission).

Un client modifié peut ignorer le bulletin. Les relais du protocole 9 appliquent aussi l'exclusion, tant que le bulletin est fermé : des jetons obtenus avant une exclusion servent encore un jour ou deux, et les relais peuvent recopier les messages qu'ils portaient pendant 8 jours au plus.

## Ce qui manque

- **Un audit de sécurité externe.**
- **La protection de l'adresse IP des clients** (Tor ou un mixnet) : dans la feuille de route, pas dans le code.
- **Les conversations de groupe.**
- **Une app Android, et l'app iPhone sur l'App Store.**
- **La synchronisation automatique dans le client en ligne de commande.** C'est vous qui lancez `barking sync`.
- **La preuve qu'une version App Store vient du code public.** Apple rechiffre et re-signe chaque app : sa somme de contrôle ne peut pas être comparée à celle d'une compilation depuis les sources. Voir [Vérifier une release](../security/verify.md#android-et-ios).

## Pour la suite

- [Sécurité](../security/index.md) : le modèle de menace complet, partie par partie.
- [Signaler une faille](../security/report.md).
